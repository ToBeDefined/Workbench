import { ViewerModelSchema, type ViewerModel } from '@wb/contracts/viewer';
import {
  DEFAULT_MAX_INLINE_BYTES,
  MAX_ALLOWED_INLINE_BYTES,
  makeAction,
  makeNativeEmbedNode,
  makeViewNode,
  sanitizeExternalHttpUrl,
  truncateUtf8ToBytes,
  utf8ByteLength,
  type TernNativeLeaf,
  type TernNativeLeafKind,
  type TernViewAction,
  type TernViewNode,
} from './view-props.js';

export interface MapViewerOptions {
  maxInlineBytes?: number | undefined;
}

export interface ViewerDegradation {
  kind: 'device_live' | 'html_sandbox';
  reason: string;
  autoOpen: false;
  url?: string | undefined;
  artifactId?: string | undefined;
}

export interface MappedTernViewer {
  kind: ViewerModel['kind'];
  tree: TernViewNode;
  nativeLeaves: Record<string, TernNativeLeaf>;
  fallbackText?: string;
  nativeLeafBudget: {
    maxInlineBytes: number;
    totalInlineBytes: number;
    totalNativeLeafTextBytes: number;
    truncatedCount: number;
  };
  degraded?: ViewerDegradation[];
  nextCursor?: string;
  annotations?: unknown[];
}

interface MapContext {
  nativeLeaves: Record<string, TernNativeLeaf>;
  degraded: ViewerDegradation[];
  maxInlineBytes: number;
  budgetRemaining: number;
  truncatedCount: number;
  seq: number;
}

function nextId(ctx: MapContext, prefix: string): string {
  ctx.seq += 1;
  return `${prefix}-${ctx.seq}`;
}

function shortHash(input: string): string {
  let h = 0x811c9dc5;
  for (let i = 0; i < input.length; i += 1) {
    h ^= input.charCodeAt(i);
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h.toString(16);
}

function addNativeLeaf(
  ctx: MapContext,
  token: string,
  kind: TernNativeLeafKind,
  fullText: string,
  opts: { lang?: string | undefined; baseToken?: string | undefined } = {},
): { token: string; windowText: string; truncated: boolean; totalBytes: number; nextOffset: number } {
  const totalBytes = utf8ByteLength(fullText);
  const allowance = Math.max(0, Math.min(ctx.budgetRemaining, ctx.maxInlineBytes));
  const win = truncateUtf8ToBytes(fullText, allowance);
  ctx.budgetRemaining = Math.max(0, ctx.budgetRemaining - win.bytes);

  const leaf: TernNativeLeaf = {
    kind,
    text: win.text,
    ...(opts.lang !== undefined ? { lang: opts.lang } : {}),
  };
  if (win.truncated) {
    ctx.truncatedCount += 1;
    leaf.truncated = true;
    leaf.totalBytes = totalBytes;
    leaf.inlineBytes = win.bytes;
    leaf.nextCursor = String(win.bytes);
    const loadToken = opts.baseToken ?? token;
    leaf.loadToken = `${loadToken}@${win.bytes}`;
    leaf.truncatedNote = `Truncated to first ${win.bytes} of ${totalBytes} bytes (native leaf budget); load remainder via token ${leaf.loadToken}`;
  }
  ctx.nativeLeaves[token] = leaf;
  return { token, windowText: win.text, truncated: win.truncated, totalBytes, nextOffset: win.bytes };
}

function mapCodeLike(
  ctx: MapContext,
  id: string,
  kind: 'code' | 'markdown',
  text: string,
  extra: { fileName?: string | undefined; lang?: string | undefined; basePath?: string | undefined; highlights?: TernViewNode['highlights']; lineStart?: number | undefined; artifactId?: string | undefined },
): TernViewNode {
  const token = `${kind}:${shortHash(id)}:${ctx.seq}`;
  const res = addNativeLeaf(ctx, token, kind, text, { lang: extra.lang });
  const node = makeNativeEmbedNode(id, res.token, extra.lang);
  node.type = kind === 'markdown' ? 'markdown_view' : 'code_view';
  if (extra.fileName !== undefined) node.props.fileName = extra.fileName;
  if (extra.basePath !== undefined) node.props.basePath = extra.basePath;
  if (extra.lineStart !== undefined) node.props.lineStart = extra.lineStart;
  if (extra.highlights !== undefined) node.highlights = extra.highlights;
  if (extra.artifactId !== undefined) node.artifactId = extra.artifactId;
  if (res.truncated) {
    const leaf = ctx.nativeLeaves[token];
    node.truncated = true;
    node.truncatedNote = leaf.truncatedNote;
    const noteChild = makeViewNode(`${id}-truncated-note`, 'truncation_notice', 'div', {
      text: leaf.truncatedNote ?? 'Content truncated',
      truncated: true,
      truncatedNote: leaf.truncatedNote,
    });
    node.children.push(noteChild);
    node.actions = [
      makeAction('load_more_viewer_content', 'Load more', {
        token: res.token,
        nextCursor: String(res.nextOffset),
        byteOffset: res.nextOffset,
      }),
    ];
  }
  return node;
}

function mapAnyNode(ctx: MapContext, model: ViewerModel, id: string): TernViewNode {
  switch (model.kind) {
    case 'markdown':
      return mapCodeLike(ctx, id, 'markdown', model.text, { basePath: model.basePath });

    case 'code': {
      const text = model.content ?? (model.artifactId ? `Artifact ${model.artifactId} (content loaded on demand)` : '');
      const node = mapCodeLike(ctx, id, 'code', text, {
        fileName: model.fileName,
        lang: model.lang,
        lineStart: model.lineStart,
        highlights: model.highlights,
        artifactId: model.artifactId,
      });
      if (model.content === undefined && model.artifactId !== undefined) {
        node.actions = [makeAction('open_artifact', 'Load code artifact', { artifactId: model.artifactId, path: model.fileName }, { artifactId: model.artifactId })];
      }
      return node;
    }

    case 'diff': {
      const root = makeViewNode(id, 'diff_view', 'div', { props: {} });
      if (model.title !== undefined) root.props.title = model.title;
      if (model.baseSha !== undefined) root.props.baseSha = model.baseSha;
      if (model.headSha !== undefined) root.props.headSha = model.headSha;
      if (model.treeHash !== undefined) root.props.treeHash = model.treeHash;

      model.files.forEach((file, idx) => {
        const fid = `${id}-file-${idx}`;
        const token = `diff:${idx}:${shortHash(file.newPath)}:${ctx.seq}`;
        const res = addNativeLeaf(ctx, token, 'diff', file.patch);
        const fileNode = makeNativeEmbedNode(fid, res.token);
        fileNode.type = 'diff_file';
        fileNode.filePath = file.newPath;
        if (file.oldPath !== undefined) fileNode.oldPath = file.oldPath;
        fileNode.props = {
          newPath: file.newPath,
          status: file.status,
          ...(file.oldPath !== undefined ? { oldPath: file.oldPath } : {}),
          ...(file.additions !== undefined ? { additions: file.additions } : {}),
          ...(file.deletions !== undefined ? { deletions: file.deletions } : {}),
        };
        if (file.nextCursor !== undefined) {
          fileNode.nextCursor = file.nextCursor;
          fileNode.props.nextCursor = file.nextCursor;
        }
        if (res.truncated) {
          const leaf = ctx.nativeLeaves[res.token];
          fileNode.truncated = true;
          fileNode.truncatedNote = leaf.truncatedNote;
          fileNode.actions = [
            makeAction('load_more_diff_file', 'Load more diff', { token: res.token, path: file.newPath, byteOffset: res.nextOffset }, { itemId: file.newPath }),
          ];
        }
        fileNode.children.push(
          makeViewNode(`${fid}-header`, 'diff_file_header', 'div', {
            text: file.newPath,
            badge: file.status,
            actions: [
              makeAction('open_native_review', 'Open file review', {
                path: file.newPath,
                ...(file.oldPath !== undefined ? { oldPath: file.oldPath } : {}),
                ...(model.headSha !== undefined ? { headSha: model.headSha } : {}),
              }, { itemId: file.newPath }),
            ],
          }),
        );
        root.children.push(fileNode);
      });

      if (model.annotations && model.annotations.length > 0) {
        const annGroup = makeViewNode(`${id}-annotations`, 'diff_annotations', 'div');
        for (const ann of model.annotations) {
          const annId = `${id}-ann-${ann.discussionId ?? ann.findingId ?? nextId(ctx, 'a')}`;
          const anNode = makeViewNode(annId, 'finding_annotation', 'div', {
            text: ann.body,
            ...(ann.findingId !== undefined ? { findingId: ann.findingId } : {}),
            ...(ann.discussionId !== undefined ? { discussionId: ann.discussionId } : {}),
            filePath: ann.path,
            tone: ann.tone ?? 'info',
            props: { line: ann.line, side: ann.side },
          });
          const lineJumpParams: Record<string, string | number | boolean> = {
            path: ann.path,
            line: ann.line,
            side: ann.side,
          };
          if (ann.findingId !== undefined) {
            anNode.actions = [
              makeAction('adopt_finding', 'Adopt finding', { findingId: ann.findingId, path: ann.path }, { findingId: ann.findingId }),
              makeAction('dismiss_finding', 'Dismiss finding', { findingId: ann.findingId }, { findingId: ann.findingId, confirm: true }),
            ];
          }
          if (ann.outdatedPosition || ann.outdated) {
            anNode.badge = 'outdated';
            anNode.props.outdatedPosition = true;
          } else {
            anNode.action = makeAction('jump_to_diff_line', 'Jump to line', lineJumpParams, { itemId: ann.discussionId });
          }
          annGroup.children.push(anNode);
        }
        root.children.push(annGroup);
      }
      return root;
    }

    case 'table': {
      const root = makeViewNode(id, 'table_view', 'table', {
        columns: model.columns.map((c) => ({ key: c.key, title: c.title, ...(c.align !== undefined ? { align: c.align } : {}) })),
        rows: model.rows.map((r) => {
          const cells: Record<string, { text: string; badge?: string; tone?: string }> = {};
          for (const col of model.columns) {
            const v = r.cells[col.key];
            if (typeof v === 'string') cells[col.key] = { text: v };
            else if (v && typeof v === 'object' && 'badge' in v) cells[col.key] = { text: v.badge, badge: v.badge, tone: v.tone };
            else cells[col.key] = { text: '' };
          }
          return { id: r.id, cells };
        }),
      });
      for (const row of model.rows) {
        const rowNode = makeViewNode(`${id}-row-${row.id}`, 'table_row', 'tr', { rowId: row.id });
        rowNode.action = makeAction('select_table_row', 'Select row', { rowId: row.id }, { itemId: row.id });
        for (const col of model.columns) {
          const v = row.cells[col.key];
          const cellNode = makeViewNode(`${id}-row-${row.id}-${col.key}`, 'table_cell', 'td', {
            text: typeof v === 'string' ? v : v?.badge ?? '',
          });
          if (v && typeof v !== 'string') {
            cellNode.badge = v.badge;
            cellNode.tone = v.tone;
          }
          rowNode.children.push(cellNode);
        }
        root.children.push(rowNode);
      }
      if (model.nextCursor !== undefined) {
        root.nextCursor = model.nextCursor;
        root.actions = [makeAction('load_more_table_rows', 'Load more rows', { nextCursor: model.nextCursor, cursor: model.nextCursor })];
      }
      return root;
    }

    case 'timeline': {
      const root = makeViewNode(id, 'timeline_view', 'div', {});
      for (const item of model.items) {
        const itemNode = makeViewNode(`${id}-item-${item.id}`, 'timeline_item', 'div', {
          itemId: item.id,
          text: item.title,
          props: { at: item.at },
          action: makeAction('select_timeline_item', item.title, { itemId: item.id }, { itemId: item.id }),
        });
        if (item.tone !== undefined) itemNode.tone = item.tone;
        if (item.body !== undefined) itemNode.children.push(makeViewNode(`${itemNode.id}-body`, 'text', 'div', { text: item.body }));
        if (item.artifactRefs && item.artifactRefs.length > 0) {
          const refsNode = makeViewNode(`${itemNode.id}-refs`, 'artifact_refs', 'div');
          item.artifactRefs.forEach((refId, i) => {
            refsNode.children.push(makeViewNode(`${itemNode.id}-ref-${i}`, 'artifact_chip', 'span', {
              text: refId,
              artifactId: refId,
              action: makeAction('open_artifact', refId, { artifactId: refId }, { artifactId: refId }),
            }));
          });
          itemNode.children.push(refsNode);
        }
        if (item.nested !== undefined) {
          itemNode.children.push(mapAnyNode(ctx, item.nested, `${itemNode.id}-nested`));
        }
        root.children.push(itemNode);
      }
      if (model.nextCursor !== undefined) root.nextCursor = model.nextCursor;
      return root;
    }

    case 'metrics': {
      const stats = model.stats.map((s) => ({ label: s.label, value: s.value, ...(s.tone !== undefined ? { tone: s.tone } : {}) }));
      const root = makeViewNode(id, 'metrics_view', 'section', { stats });
      root.props.count = stats.length;
      model.stats.forEach((s, idx) => {
        const n = makeViewNode(`${id}-stat-${idx}`, 'metric_stat', 'div', {
          text: `${s.label}: ${s.value}`,
          props: { label: s.label, value: s.value },
          ...(s.tone !== undefined ? { tone: s.tone, badge: s.value } : {}),
        });
        root.children.push(n);
      });
      if (model.series !== undefined) {
        root.series = model.series.map((s) => ({ name: s.name, points: s.points.map((p) => [...p]) }));
        model.series.forEach((s, idx) => {
          const seriesNode = makeViewNode(`${id}-series-${idx}`, 'meter_series', 'div', { text: s.name, props: { pointsCount: s.points.length } });
          root.children.push(seriesNode);
        });
      }
      return root;
    }

    case 'gallery': {
      const root = makeViewNode(id, 'gallery_view', 'div', {});
      for (const item of model.items) {
        const n = makeViewNode(`${id}-item-${item.id}`, 'gallery_item', 'figure', {
          itemId: item.id,
          text: item.caption ?? item.id,
          artifactId: item.imageArtifactId,
          props: {
            imageArtifactId: item.imageArtifactId,
            ...(item.thumbArtifactId !== undefined ? { thumbArtifactId: item.thumbArtifactId } : {}),
            ...(item.videoArtifactId !== undefined ? { videoArtifactId: item.videoArtifactId } : {}),
          },
          action: makeAction('open_artifact', item.caption ?? 'Open image', { artifactId: item.imageArtifactId }, { artifactId: item.imageArtifactId, itemId: item.id }),
        });
        root.children.push(n);
      }
      return root;
    }

    case 'dag': {
      const nodes = model.nodes.map((n) => ({ id: n.id, label: n.label, status: n.status, ...(n.subtitle !== undefined ? { subtitle: n.subtitle } : {}) }));
      const edges = model.edges.map((e) => ({ from: e.from, to: e.to, ...(e.label !== undefined ? { label: e.label } : {}) }));
      const root = makeViewNode(id, 'dag_view', 'div', { nodes, edges });
      for (const n of model.nodes) {
        root.children.push(makeViewNode(`${id}-node-${n.id}`, 'dag_node', 'div', {
          nodeId: n.id,
          text: n.label,
          badge: n.status,
          tone: n.status,
          action: makeAction('select_dag_node', n.label, { nodeId: n.id, status: n.status }, { itemId: n.id }),
        }));
      }
      return root;
    }

    case 'device_live': {
      const checked = sanitizeExternalHttpUrl(model.url);
      const safeUrl = checked.safe ? checked.normalized : '';
      const reason = checked.safe ? 'device_live requires explicit user action; shown as safe external summary' : `URL rejected (${checked.reason ?? 'unsafe'})`;
      ctx.degraded.push({
        kind: 'device_live',
        reason,
        autoOpen: false,
        ...(safeUrl ? { url: safeUrl } : {}),
      });
      const summary = `Live device (${model.deviceNativeId}) preview is not auto-opened. Open manually in browser if needed.`;
      const root = makeViewNode(id, 'device_live_safe_summary', 'div', {
        text: summary,
        props: { provider: model.provider, deviceNativeId: model.deviceNativeId, autoOpen: false },
        ...(safeUrl ? { url: safeUrl } : {}),
      });
      if (safeUrl) {
        root.actions = [
          makeAction('open_external_url', 'Open device preview in browser', { url: safeUrl, deviceNativeId: model.deviceNativeId }, { confirm: true, autoOpen: false }),
        ];
      } else {
        root.text = `Live device preview unavailable: ${reason}`;
      }
      return root;
    }

    case 'html_sandbox': {
      ctx.degraded.push({
        kind: 'html_sandbox',
        reason: 'html_sandbox is never auto-mounted in restricted Tern model; user must explicitly open artifact',
        autoOpen: false,
        artifactId: model.htmlArtifactId,
      });
      const root = makeViewNode(id, 'html_sandbox_safe_summary', 'div', {
        text: `Sandboxed HTML report ${model.htmlArtifactId} (not auto-opened). Allowed messages: ${model.allowedMessageTypes.join(', ') || 'none'}`,
        artifactId: model.htmlArtifactId,
        props: {
          htmlArtifactId: model.htmlArtifactId,
          csp: model.csp,
          allowedMessageTypes: model.allowedMessageTypes.join(','),
          autoOpen: false,
        },
      });
      root.actions = [
        makeAction('open_sandboxed_artifact', 'Open sandboxed report', {
          artifactId: model.htmlArtifactId,
          csp: model.csp,
        }, { artifactId: model.htmlArtifactId, confirm: true, autoOpen: false }),
      ];
      return root;
    }

    case 'stack': {
      const layout = model.layout ?? 'vertical';
      const root = makeViewNode(id, 'stack_view', 'div', { layout, props: { layout } });
      if (layout === 'tabs') root.type = 'tabs_view';
      else if (layout === 'split') root.type = 'split_view';
      model.children.forEach((child, idx) => {
        root.children.push(mapAnyNode(ctx, child, `${id}-child-${idx}`));
      });
      return root;
    }

    default: {
      const _exhaustive: never = model;
      void _exhaustive;
      return makeViewNode(id, 'unsupported', 'div', { text: 'Unsupported viewer model' });
    }
  }
}

export function mapViewerModelToTern(model: ViewerModel, opts: MapViewerOptions = {}): MappedTernViewer {
  const rawLimit = opts.maxInlineBytes ?? DEFAULT_MAX_INLINE_BYTES;
  const maxInlineBytes = Math.max(0, Math.min(Math.floor(rawLimit), MAX_ALLOWED_INLINE_BYTES));
  const ctx: MapContext = {
    nativeLeaves: {},
    degraded: [],
    maxInlineBytes,
    budgetRemaining: maxInlineBytes,
    truncatedCount: 0,
    seq: 0,
  };

  const tree = mapAnyNode(ctx, model, 'wb-viewer');
  let totalInlineBytes = 0;
  for (const leaf of Object.values(ctx.nativeLeaves)) {
    totalInlineBytes += utf8ByteLength(leaf.text);
  }

  const out: MappedTernViewer = {
    kind: model.kind,
    tree,
    nativeLeaves: ctx.nativeLeaves,
    nativeLeafBudget: {
      maxInlineBytes,
      totalInlineBytes: maxInlineBytes,
      totalNativeLeafTextBytes: totalInlineBytes,
      truncatedCount: ctx.truncatedCount,
    },
  };
  if (ctx.degraded.length > 0) {
    out.degraded = ctx.degraded;
    out.fallbackText = tree.text ?? '';
  } else if (model.kind === 'code' && model.content === undefined && model.artifactId) {
    out.fallbackText = `Code artifact ${model.artifactId}`;
  } else if (model.kind === 'markdown') {
    const firstLeaf = Object.values(ctx.nativeLeaves)[0];
    out.fallbackText = firstLeaf ? firstLeaf.text : model.text.slice(0, 1024);
  }
  if (model.kind === 'diff' && model.annotations !== undefined) {
    out.annotations = model.annotations.map((a) => ({ ...a }));
  }
  if ('nextCursor' in model && typeof model.nextCursor === 'string') {
    out.nextCursor = model.nextCursor;
  }
  return out;
}

export const mapViewerModel = mapViewerModelToTern;

export function mapViewerModelSafe(input: unknown, opts: MapViewerOptions = {}): MappedTernViewer {
  const parsed = ViewerModelSchema.parse(input);
  return mapViewerModelToTern(parsed, opts);
}

export type { TernViewAction, TernViewNode, TernNativeLeaf };
