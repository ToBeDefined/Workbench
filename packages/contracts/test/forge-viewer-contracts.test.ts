import { describe, expect, it } from 'vitest';
import { ViewerModelSchema, ViewerModelKindSchema, DiffAnnotationSchema } from '../src/viewer.js';
import type { ViewerModel } from '../src/viewer.js';
import {
  FORGE_METHOD_RISK_CLASS,
  ChangeRequestSchema,
  DiffRefsSchema,
  DiscussionSchema,
  PipelineJobSchema,
  NormalizedCiStatusSchema,
} from '../src/forge.js';
import type { ForgeProvider, ChangeRequest } from '../src/forge.js';
import { CapabilityManifestSchema } from '../src/capability.js';
import { forgeControlSpecs, mrListDiffSpec } from '../src/control/forge.js';

const shaA = 'a'.repeat(40);
const shaB = 'b'.repeat(40);

describe('M4 frozen forge / viewer / capability contracts', () => {
  it('ViewerModel accepts all 11 kinds including recursive stack/timeline and rejects unknown kind', () => {
    const examples: ViewerModel[] = [
      { kind: 'markdown', text: '# Hello' },
      { kind: 'code', fileName: 'App.swift', lang: 'swift', content: 'let x = 1', lineStart: 1 },
      {
        kind: 'diff',
        title: 'MR !1',
        files: [{ newPath: 'a.ts', status: 'modified', patch: '@@ -1 +1 @@' }],
        baseSha: shaA,
        headSha: shaB,
        annotations: [{ path: 'a.ts', side: 'new', line: 3, title: 't', body: 'b', tone: 'warn', oldSha: shaA, newSha: shaB, outdated: false }],
      },
      { kind: 'table', columns: [{ key: 'k', title: 'K' }], rows: [{ id: 'r1', cells: { k: { badge: 'ok', tone: 'good' } } }] },
      { kind: 'timeline', items: [{ id: 'i1', at: 1, title: 'ev', nested: { kind: 'markdown', text: 'sub' } }] },
      { kind: 'metrics', stats: [{ label: 'size', value: '12MB' }], series: [{ name: 's', points: [[1, 2]] }] },
      { kind: 'gallery', items: [{ id: 'g1', imageArtifactId: 'art1' }] },
      { kind: 'dag', nodes: [{ id: 'n1', label: 'N', status: 'done' }], edges: [{ from: 'n1', to: 'n2' }] },
      { kind: 'device_live', provider: 'baguette-web', url: 'http://127.0.0.1:1234', deviceNativeId: 'UDID' },
      { kind: 'html_sandbox', htmlArtifactId: 'artHtml', csp: "default-src 'none'", allowedMessageTypes: ['ready'] },
      { kind: 'stack', layout: 'tabs', children: [{ kind: 'markdown', text: 'child' }] },
    ];
    expect(examples).toHaveLength(11);
    expect(ViewerModelKindSchema.options).toHaveLength(11);
    for (const ex of examples) {
      const parsed = ViewerModelSchema.parse(ex);
      expect(JSON.parse(JSON.stringify(parsed))).toEqual(parsed);
    }
    expect(ViewerModelSchema.safeParse({ kind: 'unknown_widget' }).success).toBe(false);
  });

  it('diff annotations enforce positive integer lines and track old/new SHA position validity + outdated flags', () => {
    expect(() => DiffAnnotationSchema.parse({ path: 'a.ts', side: 'new', line: 0, title: 't', body: 'b' })).toThrow();
    expect(() => DiffAnnotationSchema.parse({ path: 'a.ts', side: 'new', line: -2, title: 't', body: 'b' })).toThrow();
    expect(() => DiffAnnotationSchema.parse({ path: 'a.ts', side: 'new', line: 1.5, title: 't', body: 'b' })).toThrow();
    const ok = DiffAnnotationSchema.parse({ path: 'a.ts', side: 'old', line: 2, title: 't', body: 'b', outdatedPosition: true });
    expect(ok.line).toBe(2);

    const refs = DiffRefsSchema.parse({ base_sha: shaA, start_sha: shaA, head_sha: shaB });
    const disc = DiscussionSchema.parse({
      id: 'd1',
      position: { position_type: 'text', head_sha: shaA, new_line: 5 },
      outdatedPosition: refs.head_sha !== shaA,
      notes: [{ id: 1, body: 'comment' }],
    });
    expect(disc.outdatedPosition).toBe(true);
    expect(NormalizedCiStatusSchema.parse('infra_waiting')).toBe('infra_waiting');
    expect(PipelineJobSchema.safeParse({ id: 1, name: 'build', status: 'success' }).success).toBe(true);
  });

  it('protocol shared types keep brand-specific fields only in forgeSpecific namespace', () => {
    const cr: ChangeRequest = ChangeRequestSchema.parse({
      projectId: 42,
      iid: 7,
      title: 'Draft: feature',
      sha: shaB,
      diffRefs: { base_sha: shaA, head_sha: shaB },
      forgeSpecific: { gitlabDetailedMergeStatus: 'mergeable' },
    });
    expect(cr.forgeSpecific?.gitlabDetailedMergeStatus).toBe('mergeable');
    expect(ChangeRequestSchema.safeParse({ ...cr, gitlabSpecificField: 'bad' }).success).toBe(false);

    expect(FORGE_METHOD_RISK_CLASS.createOrUpdateDraftMr).not.toBe('low');
    expect(FORGE_METHOD_RISK_CLASS.upsertReportComment).not.toBe('low');
    expect(FORGE_METHOD_RISK_CLASS.getChangeRequest).toBe('low');

    const impl: Pick<ForgeProvider, 'getChangeRequest'> = {
      async getChangeRequest({ iid }) {
        return ChangeRequestSchema.parse({ iid });
      },
    };
    return impl.getChangeRequest({ project: 'ns/repo', iid: 7 }).then((m) => expect(m.iid).toBe(7));
  });

  it('CapabilityManifest validates metadata schema with apiVersion literal 1', () => {
    const m = CapabilityManifestSchema.parse({
      id: 'forge.gitlab',
      version: '1.0.0',
      apiVersion: 1,
      displayName: 'GitLab Forge',
      requiredScopes: ['forge:read'],
      mcpTools: [{ name: 'gitlab_mr_get', riskClass: 'low' }],
      jobKinds: ['mr-sync'],
      views: [{ id: 'mr-diff', title: 'MR Diff' }],
      skillDirs: ['/tmp/skills/gitlab'],
    });
    expect(m.apiVersion).toBe(1);
    expect(CapabilityManifestSchema.safeParse({ ...m, apiVersion: 2 }).success).toBe(false);
    expect(CapabilityManifestSchema.safeParse({ ...m, id: 'BAD ID!' }).success).toBe(false);
  });

  it('forgeControlSpecs has 10 unique specs matching keys and .strict() requests', () => {
    expect(Object.keys(forgeControlSpecs).sort()).toEqual([
      'capability.list',
      'capability.reload',
      'mr.createDraft',
      'mr.discussions',
      'mr.get',
      'mr.getFileDiff',
      'mr.listDiff',
      'mr.listPipelines',
      'mr.postReport',
      'mr.reply',
    ]);
    for (const [k, s] of Object.entries(forgeControlSpecs)) expect(s.name).toBe(k);
    expect(() => mrListDiffSpec.request.parse({ iid: 1, hack: true })).toThrow();
  });
});
