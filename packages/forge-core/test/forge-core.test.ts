import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { createLocalOwnerCallerScope } from '@wb/contracts/policy';
import type { ChangeRequest, FileDiff } from '@wb/contracts/forge';
import { ToolRegistry } from '@wb/tool-gateway/registry';
import { ToolGatewayError } from '@wb/tool-gateway/types';
import type { ToolCallContextInput } from '@wb/tool-gateway/types';
import { parseGitRemoteUrl, redactRemoteUrlCredentials, resolveRemoteUrl } from '../src/remote-url.js';
import { ForgeRegistry } from '../src/register.js';
import {
  FORGE_TOOL_NAMES,
  FORGE_READ_SCOPE,
  FORGE_WRITE_SCOPE,
  DEFAULT_TRACE_MAX_BYTES,
  registerForgeTools,
} from '../src/tools.js';
import type { ForgeToolProvider } from '../src/tools.js';

const TMP_PREFIX = 'wb-for-1-test-';
const tmpDirs: string[] = [];

afterEach(() => {
  while (tmpDirs.length) {
    const d = tmpDirs.pop()!;
    try {
      const real = fs.realpathSync(d);
      if (real.startsWith(fs.realpathSync(os.tmpdir()) + path.sep) && path.basename(real).startsWith(TMP_PREFIX)) {
        fs.rmSync(real, { recursive: true, force: true });
      }
    } catch { /* ignore */ }
  }
});

function makeTmp(): string {
  const d = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), TMP_PREFIX)));
  tmpDirs.push(d);
  return d;
}

function mrFixture(iid: number, draft = true): ChangeRequest {
  return {
    forge: 'gitlab',
    iid,
    title: `MR ${iid}`,
    description: 'desc',
    state: 'opened',
    draft,
    sha: 'abc123',
    sourceBranch: `feat/${iid}`,
    targetBranch: 'main',
  };
}

function makeFakeProvider(overrides: Partial<ForgeToolProvider> = {}): ForgeToolProvider & { replyDiscussion: ReturnType<typeof vi.fn>; retryJob: ReturnType<typeof vi.fn> } {
  const base: ForgeToolProvider = {
    getChangeRequest: async ({ iid }) => mrFixture(iid, true),
    getDiffSummary: async () => ({ filesCount: 0, files: [] }),
    getFileDiff: async () => [],
    getDiscussions: async () => [],
    listPipelines: async () => [],
    getJobLogTail: async ({ jobId }) => ({ text: 'log tail', truncated: false, jobId }),
    createOrUpdateDraftMr: async (input) => ({ ...mrFixture(1, true), title: input.title }),
    upsertReportComment: async () => ({ commentId: 1, created: true }),
    replyDiscussion: async (input) => ({ id: 99, body: input.body }),
    ...overrides,
  };
  return base as ForgeToolProvider & { replyDiscussion: ReturnType<typeof vi.fn>; retryJob: ReturnType<typeof vi.fn> };
}

function ctxFor(scopeKind: 'read' | 'write' | 'owner'): ToolCallContextInput {
  if (scopeKind === 'owner') return { callerScope: createLocalOwnerCallerScope('local-test') };
  const scopes = scopeKind === 'read' ? [FORGE_READ_SCOPE] : [FORGE_READ_SCOPE, FORGE_WRITE_SCOPE];
  return { callerScope: { principalId: `agent-${scopeKind}`, scopes, kind: 'agent', channelKind: 'tool_bridge' } };
}

describe('M4-FOR-01 remote URL parsing and credential redaction', () => {
  it('parses SSH scp, SSH URL with port and HTTPS URLs, strips embedded passwords in all outputs', () => {
    const ssh = parseGitRemoteUrl('git@gitlab.futuoa.com:group/sub/repo.git');
    expect(ssh).toMatchObject({ protocol: 'ssh', host: 'gitlab.futuoa.com', projectPath: 'group/sub/repo', path: 'group/sub/repo' });

    const sshUrl = parseGitRemoteUrl('ssh://git@gitlab.example.com:2222/a/b.git');
    expect(sshUrl?.host).toBe('gitlab.example.com');
    expect(sshUrl?.port).toBe(2222);
    expect(sshUrl?.projectPath).toBe('a/b');

    const secret = 'SuperSecretPass12345';
    const httpsSecret = `https://oauth2:${secret}@gitlab.example.com/group/repo.git`;
    const parsed = parseGitRemoteUrl(httpsSecret);
    expect(parsed?.host).toBe('gitlab.example.com');
    expect(parsed?.projectPath).toBe('group/repo');
    expect(JSON.stringify(parsed).includes(secret)).toBe(false);
    expect(parsed?.sanitizedUrl).toBe('https://gitlab.example.com/group/repo.git');
    expect(redactRemoteUrlCredentials(httpsSecret)).toBe('https://gitlab.example.com/group/repo.git');
    expect(redactRemoteUrlCredentials(httpsSecret).includes(secret)).toBe(false);
  });

  it('resolves git remote from a real local repo directory via git config --get without printing embedded password', () => {
    const dir = makeTmp();
    execFileSync('git', ['init', '-q', '-b', 'main'], { cwd: dir });
    execFileSync('git', ['remote', 'add', 'origin', 'https://oauth2:Passw0rdSecret99@gitlab.example.com/ns/x.git'], { cwd: dir });

    const r = resolveRemoteUrl(dir);
    expect(r?.projectPath).toBe('ns/x');
    expect(JSON.stringify(r).includes('Passw0rdSecret99')).toBe(false);

    const reg = new ForgeRegistry();
    const fake = makeFakeProvider();
    reg.register('gitlab', fake);
    const resolved = reg.resolveForRepo(dir);
    expect(resolved?.provider).toBe(fake);
    expect(resolved?.remote.projectPath).toBe('ns/x');

    const direct = reg.resolveForRepo('git@gitlab.example.com:namespace/subgroup/proj.git');
    expect(direct?.provider).toBe(fake);
    expect(direct?.remote.projectPath).toBe('namespace/subgroup/proj');
  });
});

describe('M4-FOR-01 ForgeRegistry and forge_* tool catalog / scopes / budgets', () => {
  it('registers exactly 8 tools with read vs write scope split and forge-core has no dependency on forge-gitlab', () => {
    const reg = new ToolRegistry();
    registerForgeTools(reg, { provider: makeFakeProvider() });
    const names = reg.list().map((t) => t.name).sort();
    expect(names).toEqual([...FORGE_TOOL_NAMES].sort());
    expect(reg.list()).toHaveLength(8);

    for (const name of FORGE_TOOL_NAMES) {
      const def = reg.get(name)!;
      const isWrite = name === 'forge_mr_reply' || name === 'forge_ci_retry';
      expect(def.requiredScopes).toEqual([isWrite ? FORGE_WRITE_SCOPE : FORGE_READ_SCOPE]);
    }

    const pkgJson = JSON.parse(fs.readFileSync(path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', 'package.json'), 'utf8')) as {
      dependencies: Record<string, string>;
    };
    expect(Object.keys(pkgJson.dependencies).sort()).toEqual(['@wb/contracts', '@wb/tool-gateway', 'zod']);
  });

  it('forge_ci_trace_tail returns only <=16KB tail with job metadata, never full trace', async () => {
    const fullTrace = 'HEAD_MARKER_' + 'm'.repeat(200_000) + '_TAIL_MARKER';
    const fake = makeFakeProvider({
      getJobLogTail: async ({ jobId }) => ({
        text: fullTrace,
        truncated: false,
        jobId,
        // extra metadata preserved
        ...({ name: 'ios-unit-tests', status: 'failed', pipelineId: 77 } as Record<string, unknown>),
      } as never),
    });
    const reg = new ToolRegistry();
    registerForgeTools(reg, { provider: fake });

    const res = await reg.execute('forge_ci_trace_tail', { project: 'p', jobId: 123 }, ctxFor('read'));
    expect(res.isError).not.toBe(true);
    const sc = res.structuredContent as Record<string, unknown>;
    const text = sc.text as string;
    expect(Buffer.byteLength(text, 'utf8')).toBeLessThanOrEqual(DEFAULT_TRACE_MAX_BYTES);
    expect(Buffer.byteLength(text, 'utf8')).toBeGreaterThan(15_000);
    expect(text.endsWith('_TAIL_MARKER')).toBe(true);
    expect(text.includes('HEAD_MARKER_')).toBe(false);
    expect(sc.truncated).toBe(true);
    expect(sc.name).toBe('ios-unit-tests');
    expect(sc.status).toBe('failed');

    const smaller = await reg.execute('forge_ci_trace_tail', { project: 'p', jobId: 123, maxBytes: 4096 }, ctxFor('read'));
    expect(Buffer.byteLength((smaller.structuredContent as { text: string }).text, 'utf8')).toBeLessThanOrEqual(4096);
  });

  it('paginated list tools and file_diff honor explicit byteBudget and cursor pagination', async () => {
    const files = Array.from({ length: 80 }, (_, i) => ({
      oldPath: `src/old_file_${String(i).padStart(3, '0')}.ts`,
      newPath: `src/very/long/path/to/new_file_${String(i).padStart(3, '0')}.ts`,
      status: 'modified' as const,
      additions: i, deletions: 2,
    }));
    const fake = makeFakeProvider({
      getDiffSummary: async () => ({ filesCount: files.length, files }),
      getFileDiff: async () => [{ newPath: 'src/huge.ts', status: 'modified', patch: 'x'.repeat(60_000) } as FileDiff],
      getDiscussions: async () => Array.from({ length: 20 }, (_, i) => ({
        id: `d_${i}`, notes: [{ id: i, body: `body_${i}_` + 'b'.repeat(200) }],
      })),
      listJobs: async () => Array.from({ length: 50 }, (_, i) => ({ id: i, name: `job_${i}` + 'j'.repeat(120), status: 'passed' })),
    });
    const reg = new ToolRegistry();
    registerForgeTools(reg, { provider: fake });
    const ctx = ctxFor('read');

    // Diff files pagination with byteBudget=1024.
    const p1 = await reg.execute('forge_mr_diff_files', { project: 'p', iid: 1, byteBudget: 1024, limit: 80 }, ctx);
    expect(p1.isError).not.toBe(true);
    expect(Buffer.byteLength(JSON.stringify(p1.structuredContent), 'utf8')).toBeLessThanOrEqual(1024);
    expect(Buffer.byteLength((p1.content[0] as { text: string }).text, 'utf8')).toBeLessThanOrEqual(1024);
    const sc1 = p1.structuredContent as { files: Array<{ newPath: string }>; nextCursor?: string; truncated: boolean };
    expect(sc1.files.length).toBeGreaterThan(0);
    expect(sc1.truncated).toBe(true);
    expect(sc1.nextCursor).toBeTruthy();

    const p2 = await reg.execute('forge_mr_diff_files', { project: 'p', iid: 1, byteBudget: 1024, cursor: sc1.nextCursor!, limit: 80 }, ctx);
    const sc2 = p2.structuredContent as { files: Array<{ newPath: string }> };
    const set1 = new Set(sc1.files.map((f) => f.newPath));
    expect(sc2.files.every((f) => !set1.has(f.newPath))).toBe(true);

    // Discussions & jobs budgets.
    const disc = await reg.execute('forge_mr_discussions', { project: 'p', iid: 1, byteBudget: 1200 }, ctx);
    expect(Buffer.byteLength(JSON.stringify(disc.structuredContent), 'utf8')).toBeLessThanOrEqual(1200);
    const jobs = await reg.execute('forge_ci_jobs', { project: 'p', pipelineId: 55, byteBudget: 1000 }, ctx);
    expect(Buffer.byteLength(JSON.stringify(jobs.structuredContent), 'utf8')).toBeLessThanOrEqual(1000);

    // Single huge patch trimmed into byteBudget with cursor.
    const fd = await reg.execute('forge_mr_file_diff', { project: 'p', iid: 1, path: 'src/huge.ts', byteBudget: 1500 }, ctx);
    expect(Buffer.byteLength(JSON.stringify(fd.structuredContent), 'utf8')).toBeLessThanOrEqual(1500);
    expect((fd.structuredContent as { files: unknown[] }).files).toHaveLength(1);
  });
});

describe('M4-FOR-01 write tool authorization (task Draft MR scope and forge:write scope)', () => {
  it('agent with only read scope cannot call write tools (FORBIDDEN from tool gateway)', async () => {
    const replySpy = vi.fn(async () => ({ id: 1, body: 'ok' }));
    const fake = makeFakeProvider({ replyDiscussion: replySpy });
    const reg = new ToolRegistry();
    registerForgeTools(reg, { provider: fake, authorizedMrs: [{ project: 'p', iid: 1, draft: true }] });

    await expect(reg.execute('forge_mr_reply', { project: 'p', iid: 1, discussionId: 'd1', body: 'hi' }, ctxFor('read'))).rejects.toBeInstanceOf(ToolGatewayError);
    await expect(reg.execute('forge_mr_reply', { project: 'p', iid: 1, discussionId: 'd1', body: 'hi' }, ctxFor('read'))).rejects.toMatchObject({ code: 'FORBIDDEN' });
    expect(replySpy).not.toHaveBeenCalled();
  });

  it('agent with forge:write denied for non-authorized MR, non-Draft MR, or unconfigured scope; allowed for authorized Draft MR', async () => {
    const replySpy = vi.fn(async (input: { body: string }) => ({ id: 55, body: input.body }));
    const retrySpy = vi.fn(async () => ({ retried: true }));
    const getMr = vi.fn(async ({ iid }: { iid: number }) => mrFixture(iid, iid === 1));
    const fake = makeFakeProvider({
      getChangeRequest: getMr,
      replyDiscussion: replySpy as never,
      retryJob: retrySpy as never,
    });
    const reg = new ToolRegistry();
    registerForgeTools(reg, {
      provider: fake,
      authorizedMrs: [{ project: 'group/repo', iid: 1, draft: true }],
    });
    const writeCtx = ctxFor('write');

    // 1) MR iid=99 outside task-authorized list -> permission denied, provider write NOT called.
    const deniedOther = await reg.execute('forge_mr_reply', { project: 'group/repo', iid: 99, discussionId: 'd1', body: 'x' }, writeCtx);
    expect(deniedOther.isError).toBe(true);
    expect((deniedOther.details as { code: string }).code).toBe('POLICY_DENIED');
    expect(replySpy).not.toHaveBeenCalled();

    // 2) Authorized project mismatch also denied.
    const deniedOtherProj = await reg.execute('forge_ci_retry', { project: 'other/proj', iid: 1, jobId: 44 }, writeCtx);
    expect(deniedOtherProj.isError).toBe(true);
    expect((deniedOtherProj.details as { code: string }).code).toBe('POLICY_DENIED');
    expect(retrySpy).not.toHaveBeenCalled();

    // 3) In allowlist? Test non-Draft MR iid=2 if listed -> denied by requireDraft (provider returns draft=false).
    const reg2 = new ToolRegistry();
    registerForgeTools(reg2, { provider: fake, authorizedMrs: [{ project: 'group/repo', iid: 2, draft: false }] });
    const deniedNonDraft = await reg2.execute('forge_mr_reply', { project: 'group/repo', iid: 2, discussionId: 'd', body: 'y' }, writeCtx);
    expect(deniedNonDraft.isError).toBe(true);
    expect((deniedNonDraft.details as { code: string }).code).toBe('POLICY_DENIED');
    expect(replySpy).not.toHaveBeenCalled();

    // 4) Authorized Draft MR iid=1 (provider also confirms draft=true) -> succeeds, provider called once.
    const ok = await reg.execute('forge_mr_reply', { project: 'group/repo', iid: 1, discussionId: 'd1', body: 'looks good' }, writeCtx);
    expect(ok.isError).not.toBe(true);
    expect(replySpy).toHaveBeenCalledTimes(1);
    expect(replySpy.mock.calls[0][0]).toEqual({ project: 'group/repo', iid: 1, discussionId: 'd1', body: 'looks good' });

    const okRetry = await reg.execute('forge_ci_retry', { project: 'group/repo', iid: 1, jobId: 888 }, writeCtx);
    expect(okRetry.isError).not.toBe(true);
    expect(retrySpy).toHaveBeenCalledWith({ project: 'group/repo', jobId: 888 });

    // 5) Agent without harness-injected authorized MR list fails closed.
    const reg3 = new ToolRegistry();
    registerForgeTools(reg3, { provider: fake });
    const closed = await reg3.execute('forge_mr_reply', { project: 'group/repo', iid: 1, discussionId: 'd1', body: 'z' }, writeCtx);
    expect(closed.isError).toBe(true);
    expect((closed.details as { code: string }).code).toBe('POLICY_DENIED');

    // 6) Local owner caller passes scope layer and can reply on Draft MR.
    const okOwner = await reg.execute('forge_mr_reply', { project: 'group/repo', iid: 1, discussionId: 'd1', body: 'owner' }, ctxFor('owner'));
    expect(okOwner.isError).not.toBe(true);
  });
});
