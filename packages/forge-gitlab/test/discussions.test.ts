import { describe, expect, it } from 'vitest';
import { mapDiscussionToAnnotation, mapDiscussions, collectAnnotations, discussionToContract } from '../src/discussions.js';
import { GitLabProvider } from '../src/provider.js';

const refs = { base_sha: 'base-1', start_sha: 'start-1', head_sha: 'head-1' };

function makeDiscussion(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    id: 'disc-1',
    individual_note: false,
    notes: [
      {
        id: 11,
        body: 'Please handle null pointer here',
        system: false,
        resolvable: true,
        resolved: false,
        author: { username: 'reviewer' },
        position: {
          position_type: 'text',
          base_sha: 'base-1',
          start_sha: 'start-1',
          head_sha: 'head-1',
          new_path: 'src/foo.ts',
          old_path: 'src/foo.ts',
          new_line: 42,
          old_line: null,
        },
        ...(overrides.noteOverrides && typeof overrides.noteOverrides === 'object' ? overrides.noteOverrides : {}),
      },
    ],
    ...overrides,
  };
}

describe('M4-GLB-04 discussions position mapping', () => {
  it('maps a current-head text position discussion to an inline annotation with line number', () => {
    const mapped = mapDiscussionToAnnotation(makeDiscussion(), refs);
    expect(mapped.outdatedPosition).toBe(false);
    expect(mapped.outdated).toBe(false);
    expect(mapped.annotatable).toBe(true);
    expect(mapped.line).toBe(42);
    expect(mapped.newLine).toBe(42);
    expect(mapped.side).toBe('new');
    expect(mapped.path).toBe('src/foo.ts');
    expect(mapped.annotations).toHaveLength(1);
    expect(mapped.annotation?.line).toBe(42);
    expect(mapped.annotation?.discussionId).toBe('disc-1');
  });

  it('marks position outdated when position.head_sha is an old commit and omits line annotation', () => {
    const d = makeDiscussion();
    (d.notes as Array<Record<string, unknown>>)[0].position = {
      position_type: 'text',
      base_sha: 'old-base',
      start_sha: 'old-start',
      head_sha: 'old-head-sha',
      new_path: 'src/foo.ts',
      new_line: 17,
    };
    const mapped = mapDiscussionToAnnotation(d, refs);
    expect(mapped.outdatedPosition).toBe(true);
    expect(mapped.annotatable).toBe(false);
    expect(mapped.line).toBeUndefined();
    expect(mapped.newLine).toBeUndefined();
    expect(mapped.oldLine).toBeUndefined();
    expect(mapped.path).toBeUndefined();
    expect(mapped.annotation).toBeUndefined();
    expect(mapped.annotations).toEqual([]);
    expect(mapped.body).toContain('null pointer');

    const contract = discussionToContract(d, refs);
    expect(contract.outdatedPosition).toBe(true);
    expect(contract.annotations).toEqual([]);
  });

  it('falls back to base/start sha matching only when head_sha is absent, and rejects non-text positions', () => {
    const dNoHead = makeDiscussion();
    (dNoHead.notes as Array<Record<string, unknown>>)[0].position = {
      position_type: 'text',
      base_sha: 'base-1',
      start_sha: 'start-1',
      new_path: 'src/foo.ts',
      old_line: 9,
    };
    const ok = mapDiscussionToAnnotation(dNoHead, refs);
    expect(ok.outdatedPosition).toBe(false);
    expect(ok.line).toBe(9);
    expect(ok.side).toBe('old');

    const badType = makeDiscussion();
    (badType.notes as Array<Record<string, unknown>>)[0].position = {
      position_type: 'file',
      head_sha: 'head-1',
      new_path: 'src/foo.ts',
      new_line: 3,
    };
    const rejected = mapDiscussionToAnnotation(badType, refs);
    expect(rejected.outdatedPosition).toBe(true);
    expect(rejected.line).toBeUndefined();

    const noPosition = makeDiscussion();
    delete (noPosition.notes as Array<Record<string, unknown>>)[0].position;
    const general = mapDiscussionToAnnotation(noPosition, refs);
    expect(general.outdatedPosition).toBe(true);
    expect(general.line).toBeUndefined();
  });

  it('splits a mixed list into inline annotations and discussion-only outdated items via GitLabProvider.getDiscussions', async () => {
    const dCurrent = makeDiscussion({ id: 'd-current' });
    const dOld = makeDiscussion({ id: 'd-old' });
    (dOld.notes as Array<Record<string, unknown>>)[0].position = {
      position_type: 'text',
      head_sha: 'stale-head',
      new_path: 'src/foo.ts',
      new_line: 5,
    };

    const mappings = mapDiscussions([dCurrent, dOld], refs);
    expect(mappings).toHaveLength(2);
    const annotations = collectAnnotations(mappings);
    expect(annotations).toHaveLength(1);
    expect(annotations[0].discussionId).toBe('d-current');

    const transport = {
      glabJson: async (opts: { endpoint: string }) => {
        if (opts.endpoint.endsWith('/merge_requests/7')) {
          return {
            iid: 7,
            sha: 'head-1',
            diff_refs: refs,
            source_branch: 'feat',
            target_branch: 'main',
            state: 'opened',
            title: 'MR 7',
          };
        }
        throw new Error(`unexpected ${opts.endpoint}`);
      },
      glabPaginatedNdjson: async function* (opts: { endpoint: string }) {
        if (opts.endpoint.endsWith('/discussions')) {
          yield dCurrent;
          yield dOld;
          return;
        }
        throw new Error(`unexpected paginate ${opts.endpoint}`);
      },
    };

    const provider = new GitLabProvider({ transport });
    const discussions = await provider.getDiscussions({ project: 55, iid: 7 });
    expect(discussions).toHaveLength(2);
    const cur = discussions.find((d) => d.id === 'd-current')!;
    const old = discussions.find((d) => d.id === 'd-old')!;
    expect(cur.outdatedPosition).toBe(false);
    expect(cur.annotations?.[0]?.line).toBe(42);
    expect(old.outdatedPosition).toBe(true);
    expect(old.annotations).toEqual([]);
    expect(old.notes[0].body).toContain('null pointer');
  });

  it('getDiffSummary, getFileDiff and listPipelines read exact MR head sha and report too_large metadata', async () => {
    const calls: Array<{ method: string; endpoint: string; query?: unknown }> = [];
    const transport = {
      glabJson: async (opts: { method: string; endpoint: string; query?: unknown }) => {
        calls.push(opts);
        if (opts.endpoint.endsWith('/merge_requests/7')) {
          return {
            iid: 7,
            sha: 'head-exact',
            diff_refs: { ...refs, head_sha: 'head-exact' },
            source_branch: 'feat',
            target_branch: 'main',
            state: 'opened',
            title: 'MR 7',
            head_pipeline: { id: 999, sha: 'old-pipeline-sha', status: 'success' },
          };
        }
        if (opts.endpoint.endsWith('/pipelines')) {
          return [
            { id: 2, sha: 'other-sha', status: 'success' },
            { id: 1, sha: 'head-exact', status: 'success' },
          ];
        }
        throw new Error(`unexpected ${opts.endpoint}`);
      },
      glabPaginatedNdjson: async function* (opts: { endpoint: string }) {
        if (opts.endpoint.endsWith('/diffs')) {
          yield { old_path: 'a.ts', new_path: 'a.ts', diff: '@@ -1 +1,2 @@\n-old\n+new\n+more\n', new_file: false };
          yield { old_path: 'big.ts', new_path: 'big.ts', diff: '', too_large: true, collapsed: true };
          return;
        }
        if (opts.endpoint.includes('/jobs')) {
          yield { id: 10, name: 'build', status: 'success', allow_failure: false };
          return;
        }
        return;
      },
    };
    const provider = new GitLabProvider({ transport });
    const summary = await provider.getDiffSummary({ project: 55, iid: 7 });
    expect(summary.filesCount).toBe(2);
    expect(summary.hasTooLargeDiff).toBe(true);
    expect(summary.headSha).toBe('head-exact');

    const files = await provider.getFileDiff({ project: 55, iid: 7, path: 'a.ts' });
    expect(files).toHaveLength(1);
    expect(files[0].additions).toBeUndefined();
    expect(files[0].patch).toContain('+more');

    const pipelines = await provider.listPipelines({ project: 55, iid: 7 });
    expect(pipelines).toHaveLength(1);
    expect(pipelines[0].sha).toBe('head-exact');
    expect(pipelines[0].id).toBe(1);
    const pipeCall = calls.find((c) => c.endpoint.endsWith('/pipelines'));
    expect((pipeCall?.query as Record<string, unknown>)?.sha).toBe('head-exact');
  });
});
