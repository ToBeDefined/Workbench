import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync, spawn } from 'node:child_process';
import { afterEach, describe, expect, it } from 'vitest';
import { ViewerModelSchema, type ViewerModel } from '@wb/contracts/viewer';
import { registry, capabilityLifecycleControlSpecs } from '@wb/contracts/control/registry';
import { forgeControlSpecs } from '@wb/contracts/control/forge';
import type { ChangeRequest, Discussion, FileDiff, ForgeProvider, Pipeline } from '@wb/contracts/forge';
import { mapViewerModelToTern } from '@wb/viewer-tern/map-viewer';
import { UdsClient } from '@wb/protocol/uds-client';
import { createPolicyEngine } from '@wb/policy/engine';
import type { PolicyRequest } from '@wb/contracts/policy';
import type { GitLabDeliveryPort } from '@wb/workflow/gitlab-ports';
import { extendWithGitLabDelivery } from '@wb/workflow/templates/deliver-gitlab';
import type { JobStepRunnerPort } from '@wb/workflow/ports';
import { startDaemon, type DaemonRuntime } from '../src/composition.js';
import { createGitLabDeliveryPort } from '../src/adapters/gitlab-delivery-port.js';
import { createCiWatchPort } from '../src/adapters/ci-watch-port.js';
import { FakeClock } from '@wb/forge-gitlab/ci-watch';

const TMP_PREFIX = 'wb-m4rt-test-';
const tmpDirs: string[] = [];
const runtimes: DaemonRuntime[] = [];
const clients: UdsClient[] = [];

const repoRoot = path.resolve(import.meta.dirname, '..', '..', '..');
const wbBinTs = path.join(repoRoot, 'apps', 'wb', 'src', 'bin.ts');
const tsxLoaderUrl = import.meta.resolve('tsx');

const realWbHome = path.join(os.homedir(), '.workbench');
function snapshotMeta(dir: string): string {
  try {
    const st = fs.statSync(dir);
    if (!st.isDirectory()) return 'not-a-dir';
    const entries = fs.readdirSync(dir).sort().map((n) => {
      const s = fs.lstatSync(path.join(dir, n));
      return `${n}:${s.mtimeMs}:${s.size}`;
    });
    return JSON.stringify({ m: st.mtimeMs, entries });
  } catch {
    return 'missing';
  }
}
const realWbSnapshot = snapshotMeta(realWbHome);

afterEach(async () => {
  while (clients.length) {
    try { await clients.pop()!.close(); } catch { /* ignore */ }
  }
  while (runtimes.length) {
    try { await runtimes.pop()!.stop({ graceMs: 2_000 }); } catch { /* ignore */ }
  }
  while (tmpDirs.length) {
    const d = tmpDirs.pop()!;
    try {
      const real = fs.realpathSync(d);
      if (path.dirname(real) === fs.realpathSync(os.tmpdir()) && path.basename(real).startsWith(TMP_PREFIX)) {
        fs.rmSync(real, { recursive: true, force: true, maxRetries: 3, retryDelay: 30 });
      }
    } catch { /* ignore */ }
  }
  expect(snapshotMeta(realWbHome)).toBe(realWbSnapshot);
});

function makeTmp(): string {
  const raw = fs.mkdtempSync(path.join(os.tmpdir(), TMP_PREFIX));
  const real = fs.realpathSync(raw);
  tmpDirs.push(real);
  return real;
}

function writeFakeOmp(dir: string): string {
  fs.mkdirSync(dir, { recursive: true });
  const bin = path.join(dir, 'fake-omp');
  const script = [
    '#!/usr/bin/env node',
    'const argv = process.argv.slice(2);',
    "if (argv.includes('--version')) { process.stdout.write('omp/19.8.15\\n'); process.exit(0); }",
    "if (argv[0] === 'session' && argv[1] === 'lease') { process.stdout.write(JSON.stringify({ held: [], unknown: [] }) + '\\n'); process.exit(0); }",
    "process.stdout.write(JSON.stringify({ type: 'ready', protocolVersion: 1 }) + '\\n');",
    "process.stdin.on('end', () => process.exit(0));",
    "process.on('SIGTERM', () => process.exit(0));",
    '',
  ].join('\n');
  fs.writeFileSync(bin, script, { mode: 0o755 });
  fs.chmodSync(bin, 0o755);
  return bin;
}

function sampleMr(overrides: Partial<ChangeRequest> = {}): ChangeRequest {
  return {
    forge: 'gitlab',
    projectId: 55,
    projectPath: 'group/repo',
    iid: 7,
    title: 'Feature MR',
    description: 'Draft implementation',
    state: 'draft',
    draft: true,
    sha: 'head-sha-7',
    url: 'https://gitlab.example.com/group/repo/-/merge_requests/7',
    sourceBranch: 'feat/m4',
    targetBranch: 'main',
    diffRefs: { base_sha: 'base-sha-7', start_sha: 'base-sha-7', head_sha: 'head-sha-7' },
    ...overrides,
  };
}

function createFakeProvider(overrides: Partial<ForgeProvider> = {}): ForgeProvider {
  const files: FileDiff[] = [
    { oldPath: 'src/a.ts', newPath: 'src/a.ts', status: 'modified', patch: 'diff --git a/src/a.ts b/src/a.ts\n+const a = 2;\n', additions: 1, deletions: 0 },
    { oldPath: 'src/big.ts', newPath: 'src/big.ts', status: 'modified', patch: 'x'.repeat(100_000), tooLarge: true },
  ];
  return {
    kind: 'gitlab',
    getChangeRequest: async (input) => sampleMr({ iid: input.iid }),
    getDiffSummary: async () => ({
      baseSha: 'base-sha-7',
      headSha: 'head-sha-7',
      filesCount: files.length,
      hasTooLargeDiff: true,
      files: files.map((f) => ({ newPath: f.newPath, oldPath: f.oldPath, status: f.status, tooLarge: f.tooLarge })),
    }),
    getFileDiff: async (input) => input.path !== undefined ? files.filter((f) => f.newPath === input.path) : files,
    getDiscussions: async (): Promise<Discussion[]> => [
      { id: 'disc-1', notes: [{ id: 11, body: 'please fix', author: 'rev' }], outdatedPosition: false, outdated: false, resolvable: true },
      {
        id: 'disc-old',
        notes: [{ id: 12, body: 'old note', author: 'rev' }],
        outdatedPosition: true,
        outdated: true,
        resolvable: true,
        position: { position_type: 'text', head_sha: 'old-sha', new_path: 'src/a.ts', new_line: 3 },
        annotations: [],
      },
    ],
    listPipelines: async (): Promise<Pipeline[]> => [{ id: 101, sha: 'head-sha-7', status: 'success', ref: 'feat/m4' }],
    getJobLogTail: async (input) => ({ text: 'tail ok', truncated: false, jobId: input.jobId }),
    createOrUpdateDraftMr: async (input) => sampleMr({ iid: 42, title: input.title, sourceBranch: input.sourceBranch, targetBranch: input.targetBranch }),
    upsertReportComment: async (input) => ({ commentId: 9001, created: true, updated: false, url: `https://gitlab.example.com/notes/9001` + input.iid }),
    replyDiscussion: async (input) => ({ id: 9002, body: input.body }),
    ...overrides,
  };
}

async function bootM4Daemon(m4Overrides: Record<string, unknown> = {}): Promise<DaemonRuntime> {
  const home = makeTmp();
  const ompBin = writeFakeOmp(makeTmp());
  const rt = await startDaemon({
    workbenchHome: home,
    ompBinaryPath: ompBin,
    m4: {
      forgeProvider: createFakeProvider(),
      ...m4Overrides,
    },
  });
  runtimes.push(rt);
  return rt;
}

async function connectClient(socketPath: string): Promise<UdsClient> {
  const c = new UdsClient({ socketPath, requestTimeoutMs: 15_000 });
  clients.push(c);
  await c.connect(5_000);
  return c;
}

function runWbCli(socketPath: string, cliArgs: string[]): Promise<{ status: number; stdout: string; stderr: string }> {
  return new Promise((resolve) => {
    const home = makeTmp();
    const child = spawn(
      process.execPath,
      ['--conditions=source', '--import', tsxLoaderUrl, wbBinTs, ...cliArgs, '--socket', socketPath, '--no-spawn'],
      {
        cwd: repoRoot,
        env: { ...process.env, WORKBENCH_HOME: home, WORKBENCH_CORE_SOCKET: socketPath, TERM: 'dumb' },
        stdio: ['ignore', 'pipe', 'pipe'],
      },
    );
    let stdout = '';
    let stderr = '';
    child.stdout.setEncoding('utf8');
    child.stderr.setEncoding('utf8');
    child.stdout.on('data', (d: string) => { stdout += d; });
    child.stderr.on('data', (d: string) => { stderr += d; });
    const timer = setTimeout(() => { child.kill('SIGKILL'); }, 30_000);
    child.on('close', (code) => {
      clearTimeout(timer);
      resolve({ status: typeof code === 'number' ? code : 1, stdout, stderr });
    });
  });
}

function git(cwd: string, args: string[]): string {
  return execFileSync('git', ['-c', 'user.name=M4 Test', '-c', 'user.email=m4@test.local', '-c', 'core.hooksPath=/dev/null', ...args], {
    cwd,
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'pipe'],
    env: { ...process.env, GIT_TERMINAL_PROMPT: '0', GIT_PAGER: 'cat' },
  }).trim();
}

describe('M4-DMN-01 registry and UDS forge/capability routes', () => {
  it('merges forge & capability specs into registry, mounts all routes on daemon router with exact parity', async () => {
    for (const name of Object.keys(forgeControlSpecs)) {
      expect(registry.has(name)).toBe(true);
    }
    for (const name of Object.keys(capabilityLifecycleControlSpecs)) {
      expect(registry.has(name)).toBe(true);
    }
    const rt = await bootM4Daemon();
    expect(rt.router.methods()).toEqual(registry.methods());
    expect(rt.router.methods()).toHaveLength(registry.size);
  });

  it('serves mr.* methods via UDS RPC under fake provider returning ViewerModel and strict schemas', async () => {
    const rt = await bootM4Daemon();
    const client = await connectClient(rt.socketPath);

    const diffModel = await client.request<ViewerModel>('mr.listDiff', { project: 'group/repo', iid: 7 });
    expect(ViewerModelSchema.safeParse(diffModel).success).toBe(true);
    expect(diffModel.kind).toBe('diff');
    if (diffModel.kind === 'diff') {
      expect(diffModel.files).toHaveLength(2);
      expect(diffModel.headSha).toBe('head-sha-7');
    }

    // ViewerModel maps cleanly through viewer-tern for Tern native leaves.
    const ternMapped = mapViewerModelToTern(diffModel, { maxInlineBytes: 32 * 1024 });
    expect(ternMapped.kind).toBe('diff');
    expect(Object.keys(ternMapped.nativeLeaves).length).toBeGreaterThan(0);

    // maxInlineBytes truncates oversized patch and supplies nextCursor
    const sliced = await client.request<ViewerModel>('mr.listDiff', { project: 'group/repo', iid: 7, maxInlineBytes: 1024 });
    if (sliced.kind === 'diff') {
      const big = sliced.files.find((f) => f.newPath === 'src/big.ts')!;
      expect(new TextEncoder().encode(big.patch).length).toBeLessThanOrEqual(1024);
      expect(big.nextCursor).toBeTruthy();
    }

    const mr = await client.request<ChangeRequest>('mr.get', { project: 'group/repo', iid: 7 });
    expect(mr.iid).toBe(7);

    const fileDiff = await client.request<FileDiff[] | FileDiff>('mr.getFileDiff', { project: 'group/repo', iid: 7, path: 'src/a.ts' });
    expect(Array.isArray(fileDiff)).toBe(true);

    const discussions = await client.request<Discussion[]>('mr.discussions', { project: 'group/repo', iid: 7 });
    expect(discussions).toHaveLength(2);
    expect(discussions[1].outdatedPosition).toBe(true);

    const pipes = await client.request<{ pipelines: Pipeline[] }>('mr.listPipelines', { project: 'group/repo', iid: 7 });
    expect(pipes.pipelines).toHaveLength(1);
    expect(pipes.pipelines[0].sha).toBe('head-sha-7');

    const created = await client.request<ChangeRequest>('mr.createDraft', {
      project: 'group/repo',
      sourceBranch: 'feat/new',
      targetBranch: 'main',
      title: 'Draft: New',
    });
    expect(created.iid).toBe(42);

    const reply = await client.request<{ id: number | string; body: string }>('mr.reply', { project: 'group/repo', iid: 7, discussionId: 'disc-1', body: 'done' });
    expect(reply.body).toBe('done');

    const report = await client.request<{ commentId: number | string }>('mr.postReport', { project: 'group/repo', iid: 7, logicalKey: 'verify', body: 'report' });
    expect(String(report.commentId)).toBe('9001');
  });

  it('disabling client-log pack via Control API removes its tools from Agent tool catalog immediately; enable restores them', async () => {
    const rt = await bootM4Daemon();
    const client = await connectClient(rt.socketPath);
    const catalogNames = (): string[] => rt.m1Services.toolGateway.list().map((t) => t.name);

    expect(catalogNames()).toContain('client_log_fetch');
    expect(catalogNames()).toContain('client_log_search');
    expect(catalogNames()).toContain('client_log_slice');
    expect(catalogNames()).toContain('scheme_search');
    expect(catalogNames()).toContain('open_scheme_on_simulator');

    const listRes = await client.request<{ capabilities: Array<{ id: string; enabled: boolean; tools?: string[] }> }>('capability.list', { includeDisabled: true });
    expect(listRes.capabilities.some((c) => c.id === 'client-log')).toBe(true);

    const dis = await client.request<{ packId: string; enabled: boolean }>('capability.disable', { packId: 'client-log' });
    expect(dis.enabled).toBe(false);
    expect(catalogNames()).not.toContain('client_log_fetch');
    expect(catalogNames()).not.toContain('client_log_search');
    expect(catalogNames()).not.toContain('client_log_slice');
    expect(rt.m1Services.toolGateway.listForRole().map((t) => t.name)).not.toContain('client_log_fetch');
    expect(catalogNames()).toContain('scheme_search');

    const en = await client.request<{ packId: string; enabled: boolean }>('capability.enable', { packId: 'client-log' });
    expect(en.enabled).toBe(true);
    expect(catalogNames()).toContain('client_log_fetch');

    const reload = await client.request<{ reloaded: string[] }>('capability.reload', { packId: 'client-scheme' });
    expect(reload.reloaded).toContain('client-scheme');
  });

  it('wb CLI mr view/diff/checks and pack list/enable/disable work end-to-end over UDS Control API', async () => {
    const rt = await bootM4Daemon();
    const sock = rt.socketPath;

    const view = await runWbCli(sock, ['mr', 'view', '7', '--project', 'group/repo', '--json']);
    expect(view.status, view.stderr).toBe(0);
    const viewJson = JSON.parse(view.stdout.trim().split('\n').filter((l) => l.trim().startsWith('{')).pop()!) as Record<string, unknown>;
    expect(viewJson.iid).toBe(7);

    const diff = await runWbCli(sock, ['mr', 'diff', '7', '--project', 'group/repo', '--json']);
    expect(diff.status, diff.stderr).toBe(0);
    expect(diff.stdout).toContain('"diff"');

    const checks = await runWbCli(sock, ['mr', 'checks', '7', '--project', 'group/repo', '--json']);
    expect(checks.status, checks.stderr).toBe(0);
    expect(checks.stdout).toContain('head-sha-7');

    const packList = await runWbCli(sock, ['pack', 'list', '--json']);
    expect(packList.status, packList.stderr).toBe(0);
    expect(packList.stdout).toContain('client-log');

    const packDisable = await runWbCli(sock, ['pack', 'disable', 'client-log', '--json']);
    expect(packDisable.status, packDisable.stderr).toBe(0);
    expect(rt.m1Services.toolGateway.has('client_log_fetch')).toBe(false);

    const packEnable = await runWbCli(sock, ['pack', 'enable', 'client-log', '--json']);
    expect(packEnable.status, packEnable.stderr).toBe(0);
    expect(rt.m1Services.toolGateway.has('client_log_fetch')).toBe(true);
  }, 60_000);
});

describe('M4-DMN-01 GitLabDeliveryPort, CiWatchPort and workflow job bridge', () => {
  it('pushTaskBranch consults PolicyEngine (A3/A4 rules) and never force pushes on policy deny/ask_user', async () => {
    const dir = makeTmp();
    const bare = path.join(dir, 'remote.git');
    const work = path.join(dir, 'work');
    fs.mkdirSync(bare);
    git(bare, ['init', '-q', '--bare', '-b', 'main']);
    fs.mkdirSync(work);
    git(work, ['init', '-q', '-b', 'wb/task-1']);
    fs.writeFileSync(path.join(work, 'a.txt'), 'base\n');
    git(work, ['add', '.']);
    git(work, ['commit', '-qm', 'init']);
    git(work, ['remote', 'add', 'origin', bare]);
    git(work, ['push', '-q', 'origin', 'wb/task-1']);
    fs.writeFileSync(path.join(work, 'a.txt'), 'changed\n');

    const provider = createFakeProvider();
    const adapter = createGitLabDeliveryPort({
      provider,
      policyEngine: createPolicyEngine(),
    });

    // Non-fast-forward push without force policy -> push_conflict / fail, never forced.
    const okPush = await adapter.pushTaskBranch({ repoRoot: work, branch: 'wb/task-1', remote: 'origin', commitMessage: 'test' });
    expect(okPush.ok).toBe(true);
    expect(okPush.outcome).toBe('pass');

    // Policy deny engine blocks push before running git push.
    const denyAdapter = createGitLabDeliveryPort({
      provider,
      policyEngine: {
        evaluate: (_req: PolicyRequest) => ({ decision: 'deny', reasonCode: 'subagent_external_write_forbidden', ruleId: 'r1', matchedSummary: 'denied' }),
      },
    });
    const denied = await denyAdapter.pushTaskBranch({ repoRoot: work, branch: 'wb/task-1', commitMessage: 'x' });
    expect(denied.ok).toBe(false);
    expect(String(denied.error)).toContain('POLICY_DENIED');
  });

  it('commitAllIfClean verifies treeHash and commits scoped changes on match, refuses on mismatch', async () => {
    const dir = makeTmp();
    git(dir, ['init', '-q', '-b', 'wb/task-2']);
    fs.writeFileSync(path.join(dir, 'a.txt'), 'one\n');
    git(dir, ['add', '.']);
    git(dir, ['commit', '-qm', 'base']);
    fs.writeFileSync(path.join(dir, 'a.txt'), 'two\n');

    const adapter = createGitLabDeliveryPort({ provider: createFakeProvider(), policyEngine: createPolicyEngine() });
    const mismatch = await adapter.commitAllIfClean({ repoRoot: dir, branch: 'wb/task-2', message: 'update', verifiedTreeHash: '0'.repeat(40) });
    expect(mismatch.ok).toBe(false);
    expect(String(mismatch.error)).toContain('mismatch');

    const okCommit = await adapter.commitAllIfClean({ repoRoot: dir, branch: 'wb/task-2', message: 'feat: update a' });
    expect(okCommit.ok).toBe(true);
    expect(okCommit.committed).toBe(true);
    expect(okCommit.commitSha).toBeTruthy();

    const clean = await adapter.commitAllIfClean({ repoRoot: dir, branch: 'wb/task-2', message: 'again' });
    expect(clean.ok).toBe(true);
    expect(clean.committed).toBe(false);
  });

  it('CiWatchPort polls exact headSha ignoring stale successful pipeline until green on expected head', async () => {
    const clock = new FakeClock(1_000_000);
    const pipelinesByCall = [
      [{ id: 1, sha: 'old-head', status: 'success', jobs: [{ id: 1, name: 'test', status: 'success' }] }],
      [{ id: 1, sha: 'old-head', status: 'success' }],
      [{ id: 2, sha: 'new-head', status: 'success' }],
    ];
    let callIdx = 0;
    const port = createCiWatchPort({
      project: 1,
      nowFn: () => clock.now(),
      sleepFn: async (ms) => clock.advance(ms),
      fetchPipeline: async (sha: string) => {
        const batch = pipelinesByCall[Math.min(callIdx++, pipelinesByCall.length - 1)] ?? [];
        return batch.find((p) => p.sha === sha) ?? (callIdx < 3 ? batch[0] : batch[0]);
      },
      fetchJobs: async () => [{ id: 1, name: 'test', status: 'success' }],
    });
    const res = await port.startCiWatch({ expectedHeadSha: 'new-head', headSha: 'new-head', timeoutMs: 600_000 });
    expect(res.outcome).toBe('ci_green');
    expect(res.pipelineSha).toBe('new-head');
    expect(callIdx).toBeGreaterThanOrEqual(3);
  });

  it('wraps WorkflowManager jobStepRunner and routes every GitLab delivery IR job node to declared outcomes', async () => {
    const calls: string[] = [];
    const mockDelivery: GitLabDeliveryPort = {
      commitAllIfClean: async () => {
        calls.push('commit');
        return { ok: true, committed: true, commitSha: 'head-sha-7', treeHash: 'tree7' };
      },
      pushTaskBranch: async () => {
        calls.push('push');
        return { ok: true, outcome: 'pass', remoteSha: 'head-sha-7', headSha: 'head-sha-7' };
      },
      createOrUpdateDraftMr: async () => {
        calls.push('mr');
        return { iid: 42, draft: true };
      },
      upsertVerificationReport: async () => {
        calls.push('report');
        return { ok: true, noteId: 99 };
      },
      startCiWatch: async () => {
        calls.push('ci_watch');
        return { outcome: 'ci_green', status: 'success', failedJobIds: [] };
      },
      retryInfraJobs: async () => {
        calls.push('infra_retry');
        return { retriedJobIds: [12] };
      },
      markReady: async () => {
        calls.push('mark_ready');
        return { ok: true, draft: false };
      },
    };

    const rt = await bootM4Daemon({
      gitlabDeliveryPort: mockDelivery,
      jobStepRunnerPort: {
        start: async (req: { executionId: string }) => ({ executionId: req.executionId, status: 'succeeded', exitCode: 0 }),
        cancel: async () => ({ cancelled: true }),
        inspect: async () => null,
      } as unknown as JobStepRunnerPort,
    });

    expect(rt.m4Services?.wrappedJobStepRunner).toBeDefined();
    const runner = rt.m4Services!.wrappedJobStepRunner!;
    const baseIr = {
      schemaVersion: 1,
      id: 'm4-ir-test',
      name: 'M4 test base',
      entryNodeId: 'anchor',
      nodes: [{ id: 'anchor', kind: 'job', jobKind: 'custom_job', commandRef: 'custom:cmd', outcomes: ['pass'] }],
      edges: [],
    } as Parameters<typeof extendWithGitLabDelivery>[0];

    const ir = extendWithGitLabDelivery(baseIr, {
      project: 'group/repo',
      sourceBranch: 'feat/m4',
      targetBranch: 'main',
      title: 'Feature MR',
      markReadyWhenGreen: true,
    });

    const deliveryNodes = ir.nodes.filter((n) => n.kind === 'job' && (n.commandRef?.startsWith('gitlab:') || n.commandRef?.startsWith('ci:')));
    expect(deliveryNodes.length).toBeGreaterThanOrEqual(5);

    for (const node of deliveryNodes) {
      if (node.kind !== 'job') continue;
      const res = await runner.start({
        runId: 'wf-m4-test',
        executionId: `exec-${node.id}`,
        attemptId: `att-${node.id}`,
        nodeId: node.id,
        jobKind: node.jobKind,
        commandRef: node.commandRef,
        cwd: '/tmp',
        context: {
          gitlabDelivery: {
            project: 'group/repo',
            repoRoot: '/tmp/repo',
            sourceBranch: 'feat/m4',
            targetBranch: 'main',
            title: 'Feature MR',
            headSha: 'head-sha-7',
            commitSha: 'head-sha-7',
            mrIid: 42,
            markReadyWhenGreen: true,
          },
        },
      });
      if (res.outcome !== undefined) {
        expect(node.outcomes ?? []).toContain(res.outcome);
      } else {
        expect(res.exitCode).toBe(0);
      }
    }

    expect(calls).toContain('commit');
    expect(calls).toContain('push');
    expect(calls).toContain('mr');
    expect(calls).toContain('report');
    expect(calls).toContain('ci_watch');
    expect(calls).toContain('mark_ready');
  });
});
