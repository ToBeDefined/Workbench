import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { afterEach, describe, expect, it } from 'vitest';
import { UnknownMutationOutcomeError } from '../src/glab-runner.js';
import {
  createOrUpdateDraftMr,
  upsertDraftMr,
  upsertReportComment,
  replyDiscussion,
  pushBranch,
  markReadyMr,
  FORGE_PUSH_SCOPE,
} from '../src/mr-write.js';
import { buildCommentMarker, parseCommentMarker, hasCommentMarkerFor } from '../src/comment-marker.js';
import { uploadMrAttachment, uploadAttachmentsMarkdown } from '../src/uploads.js';
import {
  GitLabProvider,
  GITLAB_PROVIDER_METHOD_SCOPES,
  GITLAB_PROVIDER_METHOD_METADATA,
} from '../src/provider.js';

const TMP_PREFIX = 'wb-glb4-test-';
const tmpDirs: string[] = [];

afterEach(() => {
  while (tmpDirs.length) {
    const d = tmpDirs.pop()!;
    try {
      const real = fs.realpathSync(d);
      if (real.startsWith(fs.realpathSync(os.tmpdir()) + path.sep) && path.basename(real).startsWith(TMP_PREFIX)) {
        fs.rmSync(real, { recursive: true, force: true });
      }
    } catch {
      // ignore cleanup race
    }
  }
});

function makeTmp(): string {
  const d = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), TMP_PREFIX)));
  tmpDirs.push(d);
  return d;
}

interface FakeMr {
  id: number;
  iid: number;
  project_id: number;
  sha: string;
  source_branch: string;
  target_branch: string;
  state: string;
  draft: boolean;
  title: string;
  description: string;
  web_url: string;
  diff_refs: { base_sha: string; start_sha: string; head_sha: string };
}

interface FakeNote {
  id: number;
  body: string;
  system: boolean;
  web_url?: string;
}

function createFakeGitLab(opts: { timeoutOnFirstCreateMr?: boolean; timeoutOnFirstNoteCreate?: boolean } = {}) {
  const state = {
    mrs: [] as FakeMr[],
    notes: new Map<number, FakeNote[]>(),
    uploads: [] as string[],
    calls: [] as Array<{ method: string; endpoint: string; body?: Record<string, unknown> | undefined; query?: unknown }>,
    nextMrId: 100,
    nextIid: 1,
    nextNoteId: 500,
    createMrAttempts: 0,
    noteCreateAttempts: 0,
  };

  const transport = {
    glabJson: async <T = unknown>(req: { method: string; endpoint: string; bodyJson?: unknown; query?: unknown }): Promise<T> => {
      const method = req.method.toUpperCase();
      state.calls.push({ method, endpoint: req.endpoint, ...(req.bodyJson !== undefined ? { body: req.bodyJson as Record<string, unknown> } : {}), ...(req.query !== undefined ? { query: req.query } : {}) });
      const body = (req.bodyJson ?? {}) as Record<string, unknown>;

      if (method === 'GET' && req.endpoint.endsWith('/merge_requests')) {
        const q = (req.query ?? {}) as Record<string, string | undefined>;
        return state.mrs.filter((m) => (q.source_branch ? m.source_branch === q.source_branch : true) && (q.state ? m.state === q.state : true)) as unknown as T;
      }
      if (method === 'POST' && req.endpoint.endsWith('/merge_requests')) {
        state.createMrAttempts += 1;
        const iid = state.nextIid++;
        const mr: FakeMr = {
          id: state.nextMrId++,
          iid,
          project_id: 55,
          sha: 'sha-head-1',
          source_branch: String(body.source_branch),
          target_branch: String(body.target_branch),
          state: 'opened',
          draft: Boolean(body.draft ?? true),
          title: String(body.title),
          description: String(body.description ?? ''),
          web_url: `https://gitlab.example.com/g/p/-/merge_requests/${iid}`,
          diff_refs: { base_sha: 'base1', start_sha: 'start1', head_sha: 'sha-head-1' },
        };
        state.mrs.push(mr);
        if (opts.timeoutOnFirstCreateMr && state.createMrAttempts === 1) {
          throw new UnknownMutationOutcomeError('POST timed out after body delivered', { method: 'POST', endpoint: req.endpoint });
        }
        return mr as unknown as T;
      }
      const mrPutMatch = req.endpoint.match(/\/merge_requests\/(\d+)$/);
      if (mrPutMatch && method === 'PUT') {
        const iid = Number(mrPutMatch[1]);
        const mr = state.mrs.find((m) => m.iid === iid)!;
        if (body.title !== undefined) mr.title = String(body.title);
        if (body.description !== undefined) mr.description = String(body.description);
        if (body.draft !== undefined) mr.draft = Boolean(body.draft);
        return mr as unknown as T;
      }
      if (mrPutMatch && method === 'GET') {
        const iid = Number(mrPutMatch[1]);
        return state.mrs.find((m) => m.iid === iid) as unknown as T;
      }

      if (/\/discussions\/[^/]+\/notes$/.test(req.endpoint) && method === 'POST') {
        return { id: state.nextNoteId++, body: String(body.body), author: { username: 'wb-bot' }, system: false } as unknown as T;
      }
      if (req.endpoint.endsWith('/notes')) {
        const iid = Number(req.endpoint.match(/merge_requests\/(\d+)\/notes/)![1]);
        const list = state.notes.get(iid) ?? [];
        state.notes.set(iid, list);
        if (method === 'GET') return list as unknown as T;
        if (method === 'POST') {
          state.noteCreateAttempts += 1;
          const note: FakeNote = { id: state.nextNoteId++, body: String(body.body), system: false, web_url: `https://gitlab.example.com/n/${state.nextNoteId}` };
          list.push(note);
          if (opts.timeoutOnFirstNoteCreate && state.noteCreateAttempts === 1) {
            throw new UnknownMutationOutcomeError('POST note timed out', { method: 'POST', endpoint: req.endpoint });
          }
          return note as unknown as T;
        }
      }
      const noteMatch = req.endpoint.match(/\/notes\/(\d+)$/);
      if (noteMatch && method === 'PUT') {
        const id = Number(noteMatch[1]);
        for (const list of state.notes.values()) {
          const note = list.find((n) => n.id === id);
          if (note) {
            note.body = String(body.body);
            return note as unknown as T;
          }
        }
        throw new Error(`note ${id} not found`);
      }
      if (/\/discussions\/[^/]+\/notes$/.test(req.endpoint) && method === 'POST') {
        return { id: state.nextNoteId++, body: String(body.body), author: { username: 'wb-bot' }, system: false } as unknown as T;
      }
      throw new Error(`Unhandled fake glabJson: ${method} ${req.endpoint}`);
    },

    glabPaginatedNdjson: async function* (req: { endpoint: string; query?: Record<string, unknown> }) {
      if (req.endpoint.endsWith('/merge_requests')) {
        const items = (await transport.glabJson({ method: 'GET', endpoint: req.endpoint, query: req.query })) as FakeMr[];
        for (const item of items) yield item as unknown as Record<string, unknown>;
        return;
      }
      if (req.endpoint.includes('/notes')) {
        const iid = Number(req.endpoint.match(/merge_requests\/(\d+)\/notes/)![1]);
        for (const item of state.notes.get(iid) ?? []) yield item as unknown as Record<string, unknown>;
        return;
      }
      throw new Error(`Unhandled fake paginate: ${req.endpoint}`);
    },

    glabUpload: async <T = Record<string, unknown>>(req: { filePath: string; projectPath: string | number }): Promise<T> => {
      state.uploads.push(req.filePath);
      const base = path.basename(req.filePath);
      return { alt: base, url: `/uploads/hash/${base}`, markdown: `![${base}](/uploads/hash/${base})`, full_path: `/g/p/uploads/hash/${base}` } as unknown as T;
    },
  };

  return { state, transport };
}

describe('M4-GLB-04 idempotent MR write, comments, uploads and push policy', () => {
  it('createOrUpdateDraftMr creates one draft MR and updates existing open MR without duplicating after POST timeout', async () => {
    const fake = createFakeGitLab({ timeoutOnFirstCreateMr: true });
    const input = { project: 'group/proj', sourceBranch: 'feat/x', targetBranch: 'main', title: 'Add feature', description: 'body' };

    const first = await upsertDraftMr(input, { transport: fake.transport });
    expect(first.created).toBe(false);
    expect(first.updated).toBe(true);
    expect(first.recoveredAfterTimeout).toBe(true);
    expect(fake.state.mrs).toHaveLength(1);
    expect(first.mr.draft).toBe(true);

    const second = await createOrUpdateDraftMr({ ...input, title: 'Updated feature title' }, { transport: fake.transport });
    expect(second.iid).toBe(first.iid);
    expect(fake.state.mrs).toHaveLength(1);
    expect(fake.state.mrs[0].title).toMatch(/^Draft:\s+Updated feature title/);

    const posts = fake.state.calls.filter((c) => c.method === 'POST' && c.endpoint.endsWith('/merge_requests'));
    expect(posts).toHaveLength(1);
    const puts = fake.state.calls.filter((c) => c.method === 'PUT');
    expect(puts.length).toBeGreaterThanOrEqual(2);
    for (const p of fake.state.calls) {
      if (p.method === 'POST') expect(JSON.stringify(p.body)).toBeTruthy();
    }
  });

  it('creates a single new draft MR when none exists (draft:true in JSON body)', async () => {
    const fake = createFakeGitLab();
    const res = await createOrUpdateDraftMr({ project: 55, sourceBranch: 'b1', targetBranch: 'main', title: 'My MR' }, { transport: fake.transport });
    expect(res.iid).toBe(1);
    expect(res.draft).toBe(true);
    expect(fake.state.mrs).toHaveLength(1);
    const post = fake.state.calls.find((c) => c.method === 'POST')!;
    expect(post.body?.draft).toBe(true);
    expect(post.body?.source_branch).toBe('b1');

    const ready = await markReadyMr({ project: 55, iid: 1 }, { transport: fake.transport });
    expect(ready.draft).toBe(false);
  });

  it('upsertReportComment keeps exactly 1 note per logicalKey across 5 consecutive updates', async () => {
    const fake = createFakeGitLab();
    const project = 'group/proj';
    let lastId: number | string | undefined;
    for (let i = 1; i <= 5; i += 1) {
      const res = await upsertReportComment(
        { project, iid: 9, logicalKey: 'verification-report', body: `Report run ${i}\nAll checks ${i === 5 ? 'passed' : 'pending'}` },
        { transport: fake.transport },
      );
      if (lastId === undefined) {
        expect(res.created).toBe(true);
        lastId = res.commentId;
      } else {
        expect(res.created).toBe(false);
        expect(res.updated).toBe(true);
        expect(res.commentId).toBe(lastId);
      }
    }
    const notes = fake.state.notes.get(9) ?? [];
    expect(notes).toHaveLength(1);
    expect(notes[0].body).toContain('Report run 5');
    expect(notes[0].body).not.toContain('Report run 4');
    const marker = parseCommentMarker(notes[0].body)!;
    expect(marker.logicalKey).toBe('verification-report');
    expect(marker.mrIid).toBe(9);
    expect(marker.projectId).toBe('group/proj');
    expect(hasCommentMarkerFor(notes[0].body, { logicalKey: 'other-key' })).toBe(false);
    expect(hasCommentMarkerFor(notes[0].body, { logicalKey: 'verification-report', projectId: 'group/proj' })).toBe(true);
    expect(buildCommentMarker({ projectId: 'group/proj', mrIid: 9, logicalKey: 'k' })).toContain('wb-report:v1');
  });

  it('recovers upsertReportComment after note POST timeout without duplicating note', async () => {
    const fake = createFakeGitLab({ timeoutOnFirstNoteCreate: true });
    const r1 = await upsertReportComment({ project: 55, iid: 3, logicalKey: 'ci-summary', body: 'first' }, { transport: fake.transport });
    expect(r1.created).toBe(false);
    expect(r1.updated).toBe(true);
    const r2 = await upsertReportComment({ project: 55, iid: 3, logicalKey: 'ci-summary', body: 'second' }, { transport: fake.transport });
    expect(r2.commentId).toBe(r1.commentId);
    expect(fake.state.notes.get(3)).toHaveLength(1);
    expect(fake.state.noteCreateAttempts).toBe(1);
  });

  it('uploads screenshots via glabUpload --form transport and extracts markdown into report', async () => {
    const dir = makeTmp();
    const img = path.join(dir, 'screen shot.png');
    fs.writeFileSync(img, Buffer.from([0x89, 0x50, 0x4e, 0x47, 1, 2, 3]));
    const fake = createFakeGitLab();

    const single = await uploadMrAttachment({ project: 55, filePath: img }, { transport: fake.transport });
    expect(single.markdown).toBe('![screen shot.png](/uploads/hash/screen shot.png)');
    expect(single.requiredScopes).toContain('forge:write');

    const multi = await uploadAttachmentsMarkdown(55, [img], {}, { transport: fake.transport });
    expect(multi.markdowns).toHaveLength(1);
    expect(multi.combinedMarkdown).toContain('/uploads/');

    const comment = await upsertReportComment(
      { project: 55, iid: 4, logicalKey: 'with-upload', body: 'Screenshots:', uploads: [img] },
      { transport: fake.transport },
    );
    expect(comment.created).toBe(true);
    const notes = fake.state.notes.get(4)!;
    expect(notes[0].body).toContain('![screen shot.png]');
  });

  it('replyDiscussion posts a note to the specific discussion', async () => {
    const fake = createFakeGitLab();
    const note = await replyDiscussion({ project: 55, iid: 2, discussionId: 'abc123', body: 'ack' }, { transport: fake.transport });
    expect(note.body).toBe('ack');
    expect(fake.state.calls.some((c) => c.endpoint.includes('/discussions/abc123/notes') && c.method === 'POST')).toBe(true);
  });

  it('pushBranch checks ls-remote fast-forward and rejects non-ancestor remote commits with POLICY_DENIED without force', async () => {
    const root = makeTmp();
    const bare = path.join(root, 'remote.git');
    const repoA = path.join(root, 'a');
    const repoB = path.join(root, 'b');
    fs.mkdirSync(bare);
    const git = (cwd: string, args: string[]) =>
      execFileSync('git', args, { cwd, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], env: { ...process.env, GIT_TERMINAL_PROMPT: '0' } });

    git(bare, ['init', '--bare', '-b', 'main']);
    fs.mkdirSync(repoA);
    git(repoA, ['init', '-b', 'main']);
    git(repoA, ['config', 'user.email', 'a@example.invalid']);
    git(repoA, ['config', 'user.name', 'A']);
    git(repoA, ['config', 'commit.gpgsign', 'false']);
    git(repoA, ['remote', 'add', 'origin', bare]);
    fs.writeFileSync(path.join(repoA, 'a.txt'), 'one\n');
    git(repoA, ['add', '.']);
    git(repoA, ['commit', '-m', 'c1']);
    git(repoA, ['checkout', '-b', 'task-branch']);
    git(repoA, ['push', 'origin', 'task-branch']);

    fs.mkdirSync(repoB);
    git(repoB, ['init', '-b', 'main']);
    git(repoB, ['config', 'user.email', 'b@example.invalid']);
    git(repoB, ['config', 'user.name', 'B']);
    git(repoB, ['config', 'commit.gpgsign', 'false']);
    git(repoB, ['remote', 'add', 'origin', bare]);
    git(repoB, ['fetch', 'origin', 'task-branch']);
    git(repoB, ['checkout', '-b', 'task-branch', 'origin/task-branch']);
    fs.writeFileSync(path.join(repoB, 'other.txt'), 'divergent\n');
    git(repoB, ['add', '.']);
    git(repoB, ['commit', '-m', 'other commit']);
    git(repoB, ['push', 'origin', 'task-branch']);
    const divergentRemoteSha = git(bare, ['rev-parse', 'refs/heads/task-branch']).trim();

    fs.writeFileSync(path.join(repoA, 'mine.txt'), 'mine\n');
    git(repoA, ['add', '.']);
    git(repoA, ['commit', '-m', 'mine']);

    const denied = await pushBranch({ repoRoot: repoA, remote: 'origin', branch: 'task-branch' });
    expect(denied.pushed).toBe(false);
    expect(denied.ok).toBe(false);
    expect(denied.code).toBe('POLICY_DENIED');
    expect(denied.reasonCode).toBe('push_non_fast_forward');
    expect(git(bare, ['rev-parse', 'refs/heads/task-branch']).trim()).toBe(divergentRemoteSha);

    const forceDeniedWithoutPolicy = await pushBranch({
      repoRoot: repoA,
      remote: 'origin',
      branch: 'task-branch',
      expectedRemoteSha: divergentRemoteSha,
      allowForceWithLease: true,
    });
    // divergentRemoteSha is not local HEAD's ancestor, but policy allowed + exact sha match -> force-with-lease succeeds
    expect(forceDeniedWithoutPolicy.code).toBe('OK');
    expect(forceDeniedWithoutPolicy.forcedWithLease).toBe(true);

    // Fast-forward push path
    git(repoB, ['fetch', 'origin', 'task-branch']);
    git(repoB, ['reset', '--hard', 'origin/task-branch']);
    fs.writeFileSync(path.join(repoB, 'c.txt'), 'c\n');
    git(repoB, ['add', '.']);
    git(repoB, ['commit', '-m', 'fast forward base']);
    git(repoB, ['push', 'origin', 'HEAD:refs/heads/task-branch']);
    git(repoA, ['fetch', 'origin', 'task-branch']);
    git(repoA, ['merge', 'origin/task-branch']);
    const ff = await pushBranch({ repoRoot: repoA, remote: 'origin', branch: 'task-branch' });
    expect(ff.pushed).toBe(true);
    expect(ff.forcedWithLease).toBe(false);
  });

  it('pushBranch never emits bare --force or --force-with-lease without policy + exact SHA', async () => {
    const root = makeTmp();
    const bare = path.join(root, 'remote.git');
    const repoA = path.join(root, 'a');
    const repoB = path.join(root, 'b');
    fs.mkdirSync(bare);
    const git = (cwd: string, args: string[]) =>
      execFileSync('git', args, { cwd, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], env: { ...process.env, GIT_TERMINAL_PROMPT: '0' } });
    git(bare, ['init', '--bare', '-b', 'main']);
    for (const [dir, name] of [[repoA, 'A'], [repoB, 'B']] as const) {
      fs.mkdirSync(dir);
      git(dir, ['init', '-b', 'main']);
      git(dir, ['config', 'user.email', `${name}@example.invalid`]);
      git(dir, ['config', 'user.name', name]);
      git(dir, ['config', 'commit.gpgsign', 'false']);
      git(dir, ['remote', 'add', 'origin', bare]);
    }
    fs.writeFileSync(path.join(repoA, 'f.txt'), '1\n');
    git(repoA, ['add', '.']);
    git(repoA, ['commit', '-m', 'c1']);
    git(repoA, ['push', 'origin', 'main:refs/heads/topic']);
    git(repoB, ['fetch', 'origin', 'topic']);
    git(repoB, ['checkout', '-b', 'topic', 'origin/topic']);
    fs.writeFileSync(path.join(repoB, 'f.txt'), 'B version\n');
    git(repoB, ['commit', '-am', 'B']);
    git(repoB, ['push', 'origin', 'topic']);
    const remoteSha = git(bare, ['rev-parse', 'refs/heads/topic']).trim();

    fs.writeFileSync(path.join(repoA, 'f.txt'), 'A version\n');
    git(repoA, ['commit', '-am', 'A']);
    const r = await pushBranch({ repoRoot: repoA, branch: 'topic', expectedRemoteSha: remoteSha }, { policy: { allowForceWithLease: false } });
    expect(r.code).toBe('POLICY_DENIED');
    expect(r.forcedWithLease).toBe(false);
    expect(JSON.stringify(r)).not.toContain('--force ');
  });

  it('GitLabProvider implements ForgeProvider methods and exposes write scopes metadata', async () => {
    const fake = createFakeGitLab();
    const mr = await fake.transport.glabJson<FakeMr>({
      method: 'POST',
      endpoint: 'projects/55/merge_requests',
      bodyJson: { source_branch: 's', target_branch: 'main', title: 'Draft: T', draft: true },
    });
    expect(mr.iid).toBe(1);

    const provider = new GitLabProvider({
      transport: fake.transport as unknown as ConstructorParameters<typeof GitLabProvider>[0]['transport'],
    });
    const created = await provider.createOrUpdateDraftMr({ project: 55, sourceBranch: 's', targetBranch: 'main', title: 'T2' });
    expect(created.iid).toBe(1);
    expect(fake.state.mrs).toHaveLength(1);

    const comment = await provider.upsertReportComment({ project: 55, iid: 1, logicalKey: 'r', body: 'hello' });
    expect(comment.created).toBe(true);

    expect(GITLAB_PROVIDER_METHOD_SCOPES.createOrUpdateDraftMr).toContain('forge:write');
    expect(GITLAB_PROVIDER_METHOD_SCOPES.upsertReportComment).toContain('forge:write');
    expect(GITLAB_PROVIDER_METHOD_SCOPES.replyDiscussion).toContain('forge:write');
    expect(GITLAB_PROVIDER_METHOD_SCOPES.pushBranch).toContain(FORGE_PUSH_SCOPE);
    expect(GITLAB_PROVIDER_METHOD_METADATA.createOrUpdateDraftMr.isWrite).toBe(true);
    expect(GITLAB_PROVIDER_METHOD_METADATA.getChangeRequest.requiredScopes).toContain('forge:read');
    expect(provider.requiredScopes.upsertReportComment).toContain('forge:write');
    expect(provider.getMethodScopeInfo('pushBranch').requiredScopes).toContain('forge:push');
  });
});
