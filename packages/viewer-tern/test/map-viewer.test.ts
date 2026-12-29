import { describe, expect, it } from 'vitest';
import { ViewerModelSchema, type ViewerModel } from '@wb/contracts/viewer';
import { mapViewerModel, mapViewerModelToTern, mapViewerModelSafe } from '../src/map-viewer.js';

function utf8Len(s: string): number {
  return new TextEncoder().encode(s).length;
}

function assertPureJson(value: unknown): void {
  const seen = new WeakSet<object>();
  const walk = (v: unknown): void => {
    expect(typeof v).not.toBe('function');
    if (v && typeof v === 'object') {
      expect(seen.has(v)).toBe(false);
      seen.add(v);
      for (const child of Object.values(v)) walk(child);
      seen.delete(v);
    }
  };
  walk(value);
  const serialized = JSON.stringify(value);
  expect(typeof serialized).toBe('string');
}

describe('M4-VWR-01 ViewerModel -> Tern mapper', () => {
  it('maps all 11 ViewerModel kinds to JSON-serializable trees without functions or cycles', () => {
    const models: ViewerModel[] = [
      { kind: 'markdown', text: '# Title\n\nHello **world**', basePath: '/repo' },
      { kind: 'code', fileName: 'src/a.ts', lang: 'ts', content: 'const x = 1;\n', lineStart: 1, highlights: [{ from: 1, to: 1, tone: 'warn', note: 'check' }] },
      {
        kind: 'diff',
        title: 'MR diff',
        baseSha: 'b1',
        headSha: 'h1',
        files: [{ oldPath: 'a.ts', newPath: 'a.ts', status: 'modified', patch: '@@ -1 +1 @@\n-old\n+new\n', additions: 1, deletions: 1 }],
        annotations: [{ path: 'a.ts', side: 'new', line: 1, title: 'Bug', body: 'Fix null check', findingId: 'F-123', discussionId: 'D-1' }],
      },
      {
        kind: 'table',
        columns: [{ key: 'name', title: 'Name', align: 'start' }, { key: 'state', title: 'State' }],
        rows: [{ id: 'row-1', cells: { name: 'job-a', state: { badge: 'failed', tone: 'danger' } } }],
        nextCursor: 'page-2',
      },
      {
        kind: 'timeline',
        items: [{ id: 'ev-1', at: 1700000000000, title: 'Started', tone: 'info', artifactRefs: ['art-1'], nested: { kind: 'markdown', text: 'nested detail' } }],
        nextCursor: 't-cursor',
      },
      { kind: 'metrics', stats: [{ label: 'Pass rate', value: '98%', tone: 'ok' }], series: [{ name: 'latency', points: [[1, 2], [2, 3]] }] },
      { kind: 'gallery', items: [{ id: 'img-1', caption: 'Sim screenshot', imageArtifactId: 'art-img', thumbArtifactId: 'art-thumb' }] },
      { kind: 'dag', nodes: [{ id: 'n1', label: 'Build', status: 'passed' }], edges: [{ from: 'n1', to: 'n2', label: 'then' }] },
      { kind: 'device_live', provider: 'baguette-web', url: 'https://127.0.0.1:8765/live?token=abc', deviceNativeId: 'SIM-UDID-1' },
      { kind: 'html_sandbox', htmlArtifactId: 'art-html', csp: "default-src 'none'", allowedMessageTypes: ['ready'] },
      { kind: 'stack', layout: 'tabs', children: [{ kind: 'markdown', text: 'tab1' }, { kind: 'metrics', stats: [{ label: 'a', value: '1' }] }] },
    ];

    for (const model of models) {
      const parsed = ViewerModelSchema.parse(model);
      const mapped = mapViewerModelToTern(parsed);
      expect(mapped.kind).toBe(model.kind);
      assertPureJson(mapped);
      expect(mapped.tree).toBeDefined();
      expect(mapped.nativeLeaves).toBeDefined();
    }
  });

  it('caps oversized 2MB diff nativeLeaves within byte budget with truncatedNote and load token, preserving findingId/action', () => {
    const bigPatch = Array.from({ length: 46_000 }, (_, i) => `+added line ${i} 中文内容🚀 padding padding\n`).join('');
    expect(utf8Len(bigPatch)).toBeGreaterThan(2 * 1024 * 1024);
    const model: ViewerModel = {
      kind: 'diff',
      files: [{ oldPath: 'big.ts', newPath: 'big.ts', status: 'modified', patch: bigPatch }],
      annotations: [{ path: 'big.ts', side: 'new', line: 10, title: 'Hotspot', body: 'Review line 10', findingId: 'FIND-99' }],
    };

    const mapped = mapViewerModel(model);
    const totalBytes = Object.values(mapped.nativeLeaves).reduce((sum, l) => sum + utf8Len(l.text), 0);
    expect(totalBytes).toBeLessThanOrEqual(256 * 1024);
    expect(mapped.nativeLeafBudget.totalNativeLeafTextBytes).toBe(totalBytes);

    const leafEntries = Object.entries(mapped.nativeLeaves);
    expect(leafEntries.length).toBeGreaterThan(0);
    const truncatedLeaf = leafEntries.find(([, l]) => l.truncated);
    expect(truncatedLeaf).toBeDefined();
    expect(truncatedLeaf![1].truncatedNote).toBeTruthy();
    expect(truncatedLeaf![1].loadToken).toBeTruthy();
    expect(truncatedLeaf![1].nextCursor).toBeDefined();

    const serialized = JSON.stringify(mapped);
    expect(serialized).toContain('FIND-99');

    // Custom smaller budget is also strictly respected across all leaves combined
    const customBudget = 32 * 1024;
    const small = mapViewerModelToTern(model, { maxInlineBytes: customBudget });
    const smallBytes = Object.values(small.nativeLeaves).reduce((sum, l) => sum + utf8Len(l.text), 0);
    expect(smallBytes).toBeLessThanOrEqual(customBudget);
    assertPureJson(small);
  });

  it('truncates single >256KB code/markdown nativeLeaf with UTF-8 boundary safety and distinct diff file tokens', () => {
    const bigText = '中文🚀'.repeat(80_000);
    const codeMapped = mapViewerModelToTern({ kind: 'code', fileName: 'unicode.txt', lang: 'text', content: bigText });
    const leaf = Object.values(codeMapped.nativeLeaves)[0];
    expect(leaf).toBeDefined();
    expect(utf8Len(leaf.text)).toBeLessThanOrEqual(256 * 1024);
    expect(leaf.text).not.toContain('�');
    expect(leaf.truncated).toBe(true);

    const diffMapped = mapViewerModelToTern({
      kind: 'diff',
      files: [
        { newPath: 'a.ts', status: 'modified', patch: 'patch A' },
        { newPath: 'b.ts', status: 'modified', patch: 'patch B' },
      ],
    });
    const tokens = diffMapped.tree.children
      .filter((n) => n.type === 'diff_file')
      .map((n) => n.nativeToken);
    expect(tokens).toHaveLength(2);
    expect(tokens[0]).not.toBe(tokens[1]);
    expect(diffMapped.nativeLeaves[tokens[0]!].text).toBe('patch A');
    expect(diffMapped.nativeLeaves[tokens[1]!].text).toBe('patch B');
  });

  it('degrades device_live and html_sandbox to safe non-auto-open summaries without web embeds or raw HTML leaves', () => {
    const live = mapViewerModelToTern({ kind: 'device_live', provider: 'baguette-web', url: 'javascript:alert(1)', deviceNativeId: 'UDID' });
    expect(live.degraded?.[0]?.kind).toBe('device_live');
    expect(live.degraded?.[0]?.autoOpen).toBe(false);
    expect(JSON.stringify(live)).not.toContain('javascript:alert(1)');
    assertPureJson(live);

    const liveHttp = mapViewerModelToTern({ kind: 'device_live', provider: 'baguette-web', url: 'https://example.com/live', deviceNativeId: 'UDID' });
    expect(liveHttp.degraded?.[0]?.autoOpen).toBe(false);
    expect(liveHttp.fallbackText).toBeTruthy();
    expect(liveHttp.tree.actions?.[0]?.autoOpen).toBe(false);
    expect(liveHttp.tree.actions?.[0]?.confirm).toBe(true);

    const html = mapViewerModelToTern({ kind: 'html_sandbox', htmlArtifactId: 'h-1', csp: "default-src 'none'", allowedMessageTypes: [] });
    expect(html.degraded?.[0]?.kind).toBe('html_sandbox');
    expect(Object.keys(html.nativeLeaves)).toHaveLength(0);
    expect(html.tree.actions?.[0]?.autoOpen).toBe(false);
    expect(JSON.stringify(html)).not.toContain('<iframe');
  });

  it('preserves findingId/outdatedPosition handling and passes schema validation via mapViewerModelSafe', () => {
    const out = mapViewerModelSafe({
      kind: 'diff',
      files: [{ newPath: 'src/x.ts', status: 'modified', patch: 'diff --git a/src/x.ts b/src/x.ts\n' }],
      annotations: [
        { path: 'src/x.ts', side: 'new', line: 3, title: 'A', body: 'body A', findingId: 'F-1' },
        { path: 'src/x.ts', side: 'new', line: 9, title: 'B', body: 'outdated', findingId: 'F-2', outdatedPosition: true },
      ],
    });
    const json = JSON.stringify(out);
    expect(json).toContain('F-1');
    expect(json).toContain('outdatedPosition');
    expect(out.annotations).toHaveLength(2);
    assertPureJson(out);
  });
});
