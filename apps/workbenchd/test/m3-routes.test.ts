import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync, spawn } from 'node:child_process';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { CONSERVATIVE_CAPABILITIES } from '@wb/contracts/capabilities';
import type {
  AgentDriver,
  AgentSessionHandle,
  DriverContext,
  DriverHealth,
  OpenSessionSpec,
  PermissionOrUserResponse,
  PromptInput,
  SessionConfigPatch,
  SessionConfigState,
  SteerAck,
} from '@wb/contracts/agent';
import type { RuntimeEvent } from '@wb/contracts/runtime-event';
import { defaultDeviceCapabilities, type UiDriver } from '@wb/contracts/devices';
import type { MobileVerifySpec, VerificationEvidence } from '@wb/contracts/verification';
import { createLocalOwnerCallerScope } from '@wb/contracts/policy';
import { coreControlSpecs } from '@wb/contracts/control/core';
import {
  assertRegistryMatchesRouterMethods,
  composeControlSpecs,
  registry,
  workflowControlSpecs,
} from '@wb/contracts/control/registry';
import { verifyControlSpecs } from '@wb/contracts/control/verify';
import { poolControlSpecs } from '@wb/contracts/control/pool';
import { dataControlSpecs } from '@wb/contracts/control/data';
import { UdsClient } from '@wb/protocol/uds-client';
import { openDatabase, closeDatabase } from '@wb/storage/db';
import { closeAllHostLockConnections } from '@wb/workspace/pool/host-lock';
import { JobRunner } from '@wb/jobs/runner';
import { runMigrations } from '@wb/storage/migrate';
import type { MobileVerifyPort, JobStepStartRequest } from '@wb/workflow/ports';
import { startDaemon, type DaemonRuntime } from '../src/composition.js';
import { DefaultControlRouter, assertRouterRegistryParity } from '../src/router-loader.js';
import { register as registerVerifyRoutes } from '../src/routes/verify.js';
import { register as registerPoolRoutes } from '../src/routes/pool.js';
import { register as registerDataRoutes } from '../src/routes/data.js';
import { createJobStepRunnerPort } from '../src/adapters/workflow-ports.js';
import { createMobileDriverRegistry } from '../src/adapters/mobile-ports.js';
import { snapshotBeforePendingMigrations } from '../src/composition-m3.js';
import type { M3Overrides } from '../src/composition-m3.js';

const tmpDirs: string[] = [];
const dbs: Array<Parameters<typeof closeDatabase>[0]> = [];
const runtimes: DaemonRuntime[] = [];
const clients: UdsClient[] = [];

const repoRoot = path.resolve(import.meta.dirname, '..', '..', '..');
const wbBinTs = path.join(repoRoot, 'apps', 'wb', 'src', 'bin.ts');
const tsxLoaderUrl = import.meta.resolve('tsx');
const TMP_PREFIX = 'wb-m3rt-test-';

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
  closeAllHostLockConnections();
  while (dbs.length) {
    try { closeDatabase(dbs.pop()!); } catch { /* ignore */ }
  }
  while (tmpDirs.length) {
    const d = tmpDirs.pop()!;
    try {
      const real = fs.realpathSync(d);
      if (!real.startsWith(fs.realpathSync(os.tmpdir()) + path.sep)) continue;
      if (!path.basename(real).startsWith(TMP_PREFIX)) continue;
      fs.rmSync(real, { recursive: true, force: true, maxRetries: 3, retryDelay: 30 });
    } catch { /* ignore */ }
  }
  expect(snapshotMeta(realWbHome)).toBe(realWbSnapshot);
});

function makeTmp(prefix = TMP_PREFIX): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  const real = fs.realpathSync(d);
  expect(real.startsWith(fs.realpathSync(os.tmpdir()) + path.sep)).toBe(true);
  expect(path.basename(real).startsWith(TMP_PREFIX)).toBe(true);
  tmpDirs.push(real);
  return real;
}

function writeFakeOmp(dir: string): string {
  fs.mkdirSync(dir, { recursive: true });
  const bin = path.join(dir, 'fake-omp');
  const script = `#!/usr/bin/env node
const argv = process.argv.slice(2);
if (argv.includes('--version')) { process.stdout.write('omp/19.8.15\\n'); process.exit(0); }
if (argv[0] === 'session' && argv[1] === 'lease') { process.stdout.write(JSON.stringify({ held: [], unknown: [] }) + '\\n'); process.exit(0); }
process.stdout.write(JSON.stringify({ type: 'ready', protocolVersion: 1 }) + '\\n');
process.stdin.on('end', () => process.exit(0));
process.on('SIGTERM', () => process.exit(0));
`;
  fs.writeFileSync(bin, script, { mode: 0o755 });
  fs.chmodSync(bin, 0o755);
  return bin;
}

function git(cwd: string, args: string[]): string {
  return execFileSync('git', ['-c', 'user.name=M3 Route Test', '-c', 'user.email=m3@test.local', '-c', 'core.hooksPath=/dev/null', ...args], {
    cwd,
    encoding: 'utf8',
    timeout: 20_000,
    env: { ...process.env, GIT_TERMINAL_PROMPT: '0', GIT_PAGER: 'cat', LC_ALL: 'C' },
    stdio: ['ignore', 'pipe', 'pipe'],
  }).trim();
}

function initCleanRepo(dir: string): void {
  fs.mkdirSync(dir, { recursive: true });
  git(dir, ['init', '-q', '-b', 'main']);
  fs.writeFileSync(path.join(dir, 'README.md'), 'clean baseline\n');
  git(dir, ['add', '.']);
  git(dir, ['commit', '-qm', 'init']);
}

function makeEvidence(treeHash: string, id = `ev_${Math.random().toString(36).slice(2, 10)}`): VerificationEvidence {
  return {
    id,
    kind: 'ui_test',
    verdict: 'pass',
    treeHash,
    summary: 'fake mobile verification passed',
    artifacts: [],
    createdAt: Date.now(),
  };
}

type ReportFn = (attemptId: string, outcome: string) => Promise<unknown>;

class ScriptedHandle implements AgentSessionHandle {
  readonly bindingId: string;
  readonly nativeRef: { sessionId: string };
  readonly capabilities = { ...CONSERVATIVE_CAPABILITIES, persistence: 'session_id' as const, nativeFork: 'whole' as const };
  readonly received: string[] = [];
  closedFlag = false;
  private buf: RuntimeEvent[] = [];
  private wake: (() => void) | null = null;
  private seq = 0;
  private readonly timers: NodeJS.Timeout[] = [];

  constructor(
    bindingId: string,
    nativeId: string,
    private readonly opts: {
      mode: 'auto-report' | 'hold';
      onReport?: ReportFn | undefined;
      reports?: Array<{ attemptId: string; outcome: string; isError: boolean }> | undefined;
      failWriteAndDiagnose?: boolean | undefined;
    },
  ) {
    this.bindingId = bindingId;
    this.nativeRef = { sessionId: nativeId };
  }

  private push(type: string, fields: Record<string, unknown> = {}) {
    const ev = { type, eventId: `ev_${this.nativeRef.sessionId}_${++this.seq}`, bindingId: this.bindingId, nativeSeq: this.seq, occurredAt: Date.now(), ...fields } as unknown as RuntimeEvent;
    this.buf.push(ev);
    const w = this.wake;
    this.wake = null;
    if (w) w();
  }

  async send(input: PromptInput): Promise<{ localPromptId: string }> {
    const text = input.text ?? '';
    this.received.push(text);
    this.push('turn_started');
    if (this.opts.mode === 'hold') {
      return { localPromptId: input.localPromptId ?? 'lp' };
    }

    const attemptId = /Attempt ID: ([^\s]+)/.exec(text)?.[1];
    const declMatch = /Declared outcomes: \[([^\]]*)\]/.exec(text);
    const declared = declMatch ? declMatch[1].split(',').map((s) => s.trim()).filter(Boolean) : [];
    let outcome = text.includes('Plan Critic') ? 'approved' : text.includes('Independent Review') ? 'approve' : 'pass';
    if (this.opts.failWriteAndDiagnose && (text.includes('Milestone Write') || text.includes('Diagnose failing gate'))) outcome = 'fail';
    if (declared.length > 0 && !declared.includes(outcome)) outcome = declared[0];

    this.push('message_completed', { messageId: 'm1', role: 'assistant', blocks: [{ type: 'text', text: `reporting ${outcome}` }] });
    this.push('turn_completed', { stopReason: 'end_turn' });
    this.push('session_settled', { reason: 'done' });

    if (attemptId && this.opts.onReport) {
      const t = setTimeout(() => {
        void this.opts.onReport!(attemptId, outcome)
          .then((res) => {
            const isError = Boolean(res && typeof res === 'object' && (res as { isError?: boolean }).isError);
            this.opts.reports?.push({ attemptId, outcome, isError });
          })
          .catch(() => {
            this.opts.reports?.push({ attemptId, outcome, isError: true });
          });
      }, 5);
      this.timers.push(t);
    }

    return { localPromptId: input.localPromptId ?? 'lp' };
  }

  async steer(): Promise<SteerAck> { return { kind: 'injected' }; }
  async interrupt(): Promise<void> { this.push('session_settled', { reason: 'interrupt' }); }
  async configure(p: SessionConfigPatch): Promise<SessionConfigState> { return { ...p, updatedAt: Date.now() }; }
  async respondToRequest(_id: string, _r: PermissionOrUserResponse): Promise<void> {}
  async readMessages() {
    return { messages: this.received.map((t, i) => ({ role: 'user', content: t, nativeSeq: i + 1 })), hasMore: false };
  }
  async close(_opts: { park?: boolean }): Promise<void> {
    if (this.closedFlag) return;
    this.closedFlag = true;
    for (const t of this.timers.splice(0)) clearTimeout(t);
    const w = this.wake;
    this.wake = null;
    if (w) w();
  }
  async *subscribe(): AsyncIterable<RuntimeEvent> {
    let i = 0;
    for (;;) {
      while (i < this.buf.length) yield this.buf[i++]!;
      if (this.closedFlag) return;
      await new Promise<void>((r) => { this.wake = r; });
      if (this.closedFlag && i >= this.buf.length) return;
    }
  }
}

class ScriptedDriver implements AgentDriver {
  readonly kind: AgentDriver['kind'] = 'omp-rpc';
  readonly handles: ScriptedHandle[] = [];
  constructor(
    private readonly opts: {
      mode: 'auto-report' | 'hold';
      onReport?: ReportFn | undefined;
      reports?: Array<{ attemptId: string; outcome: string; isError: boolean }> | undefined;
      failWriteAndDiagnose?: boolean | undefined;
    },
  ) {}
  async probe(): Promise<DriverHealth> { return { ok: true, status: 'healthy', checkedAt: Date.now() }; }
  async open(spec: OpenSessionSpec, _ctx: DriverContext): Promise<AgentSessionHandle> {
    const h = new ScriptedHandle(spec.bindingId ?? `b_${this.handles.length}`, `nat_${this.handles.length + 1}`, this.opts);
    this.handles.push(h);
    return h;
  }
}

async function bootDaemon(opts: { m3?: M3Overrides; driver?: ScriptedDriver } = {}): Promise<DaemonRuntime> {
  const home = makeTmp();
  const ompBin = writeFakeOmp(makeTmp());
  const driver = opts.driver ?? new ScriptedDriver({ mode: 'hold' });
  const rt = await startDaemon({
    workbenchHome: home,
    ompBinaryPath: ompBin,
    sessionServiceDrivers: { 'omp-rpc': driver },
    ...(opts.m3 !== undefined ? { m3: opts.m3 } : {}),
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

async function waitUntil(pred: () => boolean | Promise<boolean>, timeoutMs = 10_000, label = 'condition'): Promise<void> {
  const t0 = Date.now();
  for (;;) {
    if (await pred()) return;
    if (Date.now() - t0 > timeoutMs) throw new Error(`waitUntil timeout: ${label}`);
    await new Promise((r) => setTimeout(r, 25));
  }
}

async function runWbCliAsync(argv: string[]): Promise<{ status: number; stdout: string; stderr: string }> {
  const home = makeTmp();
  return new Promise((resolve) => {
    const child = spawn(
      process.execPath,
      ['--conditions=source', '--import', tsxLoaderUrl, wbBinTs, ...argv],
      {
        cwd: repoRoot,
        env: {
          ...process.env,
          WORKBENCH_HOME: home,
          WORKBENCH_CORE_SOCKET: path.join(home, 'nonexistent.sock'),
        },
        stdio: ['ignore', 'pipe', 'pipe'],
      },
    );
    let stdout = '';
    let stderr = '';
    child.stdout.setEncoding('utf8');
    child.stderr.setEncoding('utf8');
    child.stdout.on('data', (d: string) => { stdout += d; });
    child.stderr.on('data', (d: string) => { stderr += d; });
    const timer = setTimeout(() => { child.kill('SIGKILL'); }, 35_000);
    child.on('close', (code) => {
      clearTimeout(timer);
      resolve({ status: typeof code === 'number' ? code : 1, stdout, stderr });
    });
  });
}

describe('M3-DMN-01 registry, parity and route mounting', () => {
  it('registry aggregates pool/data/verify/workflow specs, daemon router methods match exactly, missing/extra rejected', async () => {
    for (const name of [
      'pool.list', 'pool.admit',
      'data.status', 'data.backup',
      'project.detect', 'verify.start', 'verify.status', 'evidence.list', 'device.list', 'device.lease', 'device.release',
      'workflow.start', 'workflow.status', 'workflow.pause', 'workflow.resume', 'workflow.cancel', 'workflow.subscribe', 'workflow.reportOutcome',
    ]) {
      expect(registry.has(name), `registry has ${name}`).toBe(true);
    }
    expect(workflowControlSpecs['workflow.start']).toBeDefined();
    expect(verifyControlSpecs['verify.start']).toBeDefined();
    expect(poolControlSpecs['pool.list']).toBeDefined();
    expect(dataControlSpecs['data.status']).toBeDefined();
    expect(() => composeControlSpecs([poolControlSpecs, poolControlSpecs])).toThrow(/Duplicate/);

    const rt = await bootDaemon();
    expect(rt.router.methods()).toEqual(registry.methods());
    expect(rt.router.methods()).toHaveLength(registry.size);

    const missingPool = { methods: () => registry.methods().filter((m) => m !== 'pool.list') };
    expect(() => assertRouterRegistryParity(missingPool)).toThrow(/pool\.list/);

    const extraMethod = { methods: () => [...registry.methods(), 'extra.unregisteredMethod'] };
    expect(() => assertRouterRegistryParity(extraMethod)).toThrow(/extra\.unregisteredMethod/);

    expect(() =>
      assertRegistryMatchesRouterMethods(Object.values(coreControlSpecs), []),
    ).toThrow(/Only in registry/);
  });

  it('routes/verify.ts registers every verify + workflow spec via router.register and delegates to mock m3Services', async () => {
    const router = new DefaultControlRouter();
    const mockM3 = {
      projectDetect: async () => ({ profile: { version: 1 }, warnings: [], cached: false }),
      handleOutcomeReport: async () => ({ accepted: true }),
      verifyService: {
        start: async () => ({ runId: 'vr_mock', status: 'queued' }),
        status: () => ({ runId: 'vr_mock', status: 'queued', evidenceIds: [] }),
        listEvidence: () => ({ evidence: [] }),
        listDevices: () => ({ devices: [] }),
        leaseDevice: async () => ({ lease: { leaseId: 'l1' } }),
        releaseDevice: async () => ({ leaseId: 'l1', released: true, status: 'released' }),
      },
      workflowManager: {
        start: async () => ({ runId: 'wfr_mock', status: 'running' }),
        status: () => ({ runId: 'wfr_mock', status: 'running' }),
        pause: async () => ({ runId: 'wfr_mock', status: 'paused' }),
        resume: async () => ({ runId: 'wfr_mock', status: 'running' }),
        cancel: async () => ({ runId: 'wfr_mock', status: 'cancelled' }),
        subscribe: () => (async function* () { yield { runId: 'wfr_mock', status: 'running' }; })(),
      },
    };
    registerVerifyRoutes(router, { m3Services: mockM3 });
    expect(router.methods().sort()).toEqual([
      ...Object.keys(verifyControlSpecs),
      ...Object.keys(workflowControlSpecs),
    ].sort());

    const scope = createLocalOwnerCallerScope('m3-mock-test');
    const r = await router.call('project.detect', { repoRoot: '/tmp' }, { callerScope: scope }) as { profile: Record<string, unknown> };
    expect(r.profile).toEqual({ version: 1 });
    const w = await router.call('workflow.start', { task: 'mock task' }, { callerScope: scope }) as { runId: string };
    expect(w.runId).toBe('wfr_mock');
    const wo = await router.call('workflow.reportOutcome', { attemptId: 'a1', outcome: 'pass' }, { callerScope: scope }) as { accepted: boolean };
    expect(wo.accepted).toBe(true);

    const emptyRouter = new DefaultControlRouter();
    registerVerifyRoutes(emptyRouter, {});
    expect(emptyRouter.methods()).toEqual([]);
  });

  it('mock ctx.pool and ctx.lifecycle mount routes/pool.ts and routes/data.ts and execute via router.call', async () => {
    const scope = createLocalOwnerCallerScope('m3-mock-pool');
    const poolRouter = new DefaultControlRouter();
    const mockPool = {
      list: vi.fn(async () => ({ ok: true, slots: [{ id: 's1', state: 'available' }] })),
      import: vi.fn(async () => ({ ok: true, poolId: 'p1' })),
      admit: vi.fn(async () => ({ ok: true, slot: { id: 's1' } })),
      disable: vi.fn(async () => ({ ok: true })),
      drain: vi.fn(async () => ({ ok: true })),
      reconcile: vi.fn(async () => ({ ok: true })),
      inspect: vi.fn(async () => ({ ok: true, backups: [] })),
    };
    registerPoolRoutes(poolRouter, { pool: mockPool });
    expect(poolRouter.methods().sort()).toEqual(Object.keys(poolControlSpecs).sort());
    const listed = await poolRouter.call('pool.list', {}, { callerScope: scope }) as { slots: unknown[] };
    expect(listed.slots).toHaveLength(1);
    expect(mockPool.list).toHaveBeenCalledTimes(1);
    await poolRouter.call('pool.inspect', { slotId: 's1' }, { callerScope: scope });
    expect(mockPool.inspect).toHaveBeenCalled();

    const dataRouter = new DefaultControlRouter();
    const mockLifecycle = {
      status: vi.fn(async () => ({ ok: true, capacity: { inPressure: false } })),
      sweep: vi.fn(async () => ({ ok: true, swept: 0 })),
      archive: vi.fn(async () => ({ ok: true })),
      backup: vi.fn(async () => ({ ok: true, snapshotDir: '/tmp/snap' })),
      verifyRestore: vi.fn(async () => ({ ok: true })),
      purge: vi.fn(async () => ({ ok: true })),
    };
    registerDataRoutes(dataRouter, { lifecycle: mockLifecycle });
    expect(dataRouter.methods().sort()).toEqual(Object.keys(dataControlSpecs).sort());
    const st = await dataRouter.call('data.status', {}, { callerScope: scope }) as { ok: boolean };
    expect(st.ok).toBe(true);
    expect(mockLifecycle.status).toHaveBeenCalled();
    await dataRouter.call('data.backup', {}, { callerScope: scope });
    expect(mockLifecycle.backup).toHaveBeenCalled();
  });

  it('real daemon mounts ctx.pool and ctx.lifecycle: pool import/admit and data.status/sweep work over UDS', async () => {
    const rt = await bootDaemon();
    const client = await connectClient(rt.socketPath);

    const dataStatus = await client.request<{ ok: boolean; capacity: unknown }>('data.status', {});
    expect(dataStatus.ok).toBe(true);
    expect(dataStatus.capacity).toBeTruthy();
    const swept = await client.request<Record<string, unknown>>('data.sweep', { dryRun: true });
    expect(swept).toBeTruthy();

    const parent = path.join(makeTmp(), 'pool-parent');
    initCleanRepo(path.join(parent, 'SlotA'));
    initCleanRepo(path.join(parent, 'SlotB'));

    const imp = await client.request<{ poolId: string; slots: Array<{ id: string; state: string; enabled: boolean }> }>('pool.import', {
      dir: parent,
      ownership: 'dedicated',
      name: 'm3-pool',
      projectKey: 'm3-proj',
      slotDirs: ['SlotA', 'SlotB'],
    });
    expect(imp.slots.length).toBe(2);
    for (const s of imp.slots) {
      expect(s.state).toBe('admission_pending');
      expect(s.enabled).toBe(false);
    }

    const firstId = imp.slots[0].id;
    await client.request('pool.admit', { slotId: firstId });
    const after = await client.request<{ slots: Array<{ id: string; state: string; enabled: boolean }> }>('pool.list', { poolId: imp.poolId });
    const admitted = after.slots.find((s) => s.id === firstId);
    expect(admitted?.enabled).toBe(true);
    expect(admitted?.state).not.toBe('admission_pending');
  });
});

describe('M3-DMN-01 verify, evidence, writer barrier, devices and workflow ports', () => {
  it('project.detect + verify.start + evidence.list + EvidencePack work and writer prompt is blocked by barrier until gate completes', async () => {
    let startedResolve!: () => void;
    const startedP = new Promise<void>((r) => { startedResolve = r; });
    let releaseMobile!: () => void;
    const gateP = new Promise<void>((r) => { releaseMobile = r; });

    const runWithReport = vi.fn(async (spec: MobileVerifySpec) => {
      startedResolve();
      await Promise.race([
        gateP,
        new Promise<void>((r) => { setTimeout(r, 8_000); }),
      ]);
      return { evidence: [makeEvidence(spec.treeHash, 'ev_fake_mobile_1')], report: { gateEvaluation: { verdict: 'pass' } } };
    });

    const rt = await bootDaemon({
      m3: {
        mobileVerifier: { runWithReport, run: async (s) => (await runWithReport(s)).evidence },
        detectRunner: async () => ({ exitCode: 1, stdout: '', stderr: 'offline detect probe disabled' }),
      },
    });
    const client = await connectClient(rt.socketPath);

    const repoDir = makeTmp();
    fs.writeFileSync(path.join(repoDir, 'package.json'), JSON.stringify({ name: 'm3-demo', scripts: { test: 'vitest' } }));
    const det = await client.request<{ profile: Record<string, unknown>; warnings: string[] }>('project.detect', { repoRoot: repoDir });
    expect(det.profile).toBeTruthy();
    expect(Array.isArray(det.warnings)).toBe(true);

    const taskId = 'task_wb_barrier_1';
    const threadId = 'th_writer_barrier_1';
    await client.request('thread.open', { threadId, taskId, cwd: repoDir, driverKind: 'omp-rpc', mode: 'managed' });
    const firstPrompt = await client.request<{ status?: string }>('thread.prompt', { threadId, text: 'first edit before gate' });
    expect(firstPrompt.status).not.toBe('failed');

    const started = await client.request<{ runId: string; status: string }>('verify.start', {
      spec: {
        taskId,
        platform: 'ios',
        treeHash: 'wb_barrier_tree_01',
        mobile: {
          treeHash: 'wb_barrier_tree_01',
          platform: 'ios',
          gateId: 'mobile_ui_gate',
          scenarios: [{ id: 'sc_login', successCriteria: ['login screen renders'] }],
        },
      },
    });
    await startedP;
    await waitUntil(() => rt.m3Services!.writerBarrier.isBlocked([`thread:${threadId}`]), 5_000, 'writer barrier active for writer thread');

    await expect(client.request('thread.prompt', { threadId, text: 'second edit during gate' })).rejects.toMatchObject({
      domainCode: 'WORKTREE_BUSY',
      reasonCode: 'writer_gate_barrier_active',
    });
    await expect(rt.sessionService.prompt({ threadId, text: 'direct sessionService prompt during gate' })).rejects.toMatchObject({
      code: 'WORKTREE_BUSY',
      reasonCode: 'writer_gate_barrier_active',
    });

    releaseMobile();
    let state = await client.request<{ status: string }>('verify.status', { runId: started.runId });
    const deadline = Date.now() + 10_000;
    while (!['passed', 'failed', 'inconclusive', 'infrastructure_error', 'cancelled'].includes(state.status) && Date.now() < deadline) {
      await new Promise((r) => setTimeout(r, 60));
      state = await client.request<{ status: string }>('verify.status', { runId: started.runId });
    }
    expect(state.status).toBe('passed');

    const full = await client.request<{ status: string; verdict?: string; treeHash?: string; evidenceIds: string[]; summary?: string }>('verify.status', {
      runId: started.runId,
    });
    expect(full.verdict).toBe('pass');
    expect(full.treeHash).toBe('wb_barrier_tree_01');
    expect(full.evidenceIds).toContain('ev_fake_mobile_1');
    const packMatch = /EvidencePack:\s*(\S+)/.exec(full.summary ?? '');
    expect(packMatch).not.toBeNull();
    const packPath = packMatch![1];
    expect(fs.existsSync(packPath)).toBe(true);
    expect(fs.readFileSync(packPath, 'utf8')).toContain('wb_barrier_tree_01');

    const listedEv = await client.request<{ evidence: VerificationEvidence[] }>('evidence.list', { treeHash: 'wb_barrier_tree_01', limit: 20 });
    expect(listedEv.evidence.some((e) => e.id === 'ev_fake_mobile_1' && e.verdict === 'pass')).toBe(true);

    await waitUntil(() => !rt.m3Services!.writerBarrier.isBlocked([`thread:${threadId}`]), 5_000, 'writer barrier released after gate');
    const thirdPrompt = await client.request<{ status?: string }>('thread.prompt', { threadId, text: 'third edit after gate finished' });
    expect(thirdPrompt.status).toBe('sent');

    const idemSpec = {
      taskId: 'task_idem_wb',
      platform: 'ios' as const,
      repoRoot: repoDir,
      treeHash: 'idem_tree_0001',
      profile: { commands: [[process.execPath, '-e', 'process.exit(0)']] },
      idempotencyKey: 'idem-key-m3-1',
    };
    const r1 = await client.request<{ runId: string }>('verify.start', { spec: idemSpec });
    const r2 = await client.request<{ runId: string }>('verify.start', { spec: idemSpec });
    expect(r1.runId).toBe(r2.runId);
    await waitUntil(async () => (await rt.m3Services!.verifyService.waitForRun(r1.runId, 100)).status === 'passed', 5_000, 'idempotent command verify passed');
  }, 45_000);

  it('device.list/lease/release via UDS acquires and releases lease, and lease release closes baguette persistent input session', async () => {
    const releasedLeases: Array<{ nativeId: string }> = [];
    const fakeBaguette = {
      kind: 'baguette' as const,
      supports: () => true,
      observe: vi.fn(),
      act: vi.fn(),
      capture: vi.fn(),
      releaseLease: vi.fn((l: { nativeId: string }) => { releasedLeases.push({ nativeId: l.nativeId }); }),
      close: vi.fn(),
    };
    const fakeSimUse = {
      kind: 'sim-use' as const,
      supports: () => true,
      observe: vi.fn(),
      act: vi.fn(),
      capture: vi.fn(),
      releaseLease: vi.fn(),
      close: vi.fn(),
    };
    const rt = await bootDaemon({
      m3: { baguetteDriver: fakeBaguette as unknown as UiDriver, simUseDriver: fakeSimUse as unknown as UiDriver },
    });
    const client = await connectClient(rt.socketPath);

    const emptyList = await client.request<{ devices: unknown[] }>('device.list', { platform: 'ios' });
    expect(emptyList.devices).toEqual([]);

    const now = Date.now();
    rt.db.prepare(
      `INSERT INTO devices (id, platform, kind, native_id, name, os_version, owned_by_workbench, pool_id, state, capabilities_json, labels_json, created_at, updated_at)
       VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?)`,
    ).run(
      'dev_wb_ios_1', 'ios', 'simulator', 'UDID-WB-M3-1', 'WB Test Sim', '18.0', 1, 'default', 'clean',
      JSON.stringify(defaultDeviceCapabilities('ios', 'simulator')), '{}', now, now,
    );

    const listed = await client.request<{ devices: Array<{ id: string; nativeId: string }> }>('device.list', { platform: 'ios' });
    expect(listed.devices.some((d) => d.id === 'dev_wb_ios_1' && d.nativeId === 'UDID-WB-M3-1')).toBe(true);

    const leased = await client.request<{ lease: { leaseId: string; status: string; nativeId: string } }>('device.lease', {
      requirement: { platform: 'ios', requiredCapabilities: [], allowOwnedOnly: true },
    });
    expect(leased.lease.leaseId).toBeTruthy();
    expect(leased.lease.nativeId).toBe('UDID-WB-M3-1');

    const rel = await client.request<{ leaseId: string; released: boolean; status: string }>('device.release', {
      leaseId: leased.lease.leaseId,
      finalState: 'clean',
    });
    expect(rel.released).toBe(true);
    expect(fakeBaguette.releaseLease).toHaveBeenCalled();
    expect(releasedLeases.some((l) => l.nativeId === 'UDID-WB-M3-1')).toBe(true);

    const reg = createMobileDriverRegistry({ baguetteDriver: fakeBaguette as unknown as UiDriver, simUseDriver: fakeSimUse as unknown as UiDriver });
    const iosSim = listed.devices.find((d) => d.id === 'dev_wb_ios_1');
    expect(iosSim).toBeTruthy();
    const iosTarget = (await rt.m3Services!.verifyService.listDevices({ platform: 'ios' })).devices[0];
    expect(reg.forTarget(iosTarget)).toBe(fakeBaguette);
    const androidTarget = { ...iosTarget, platform: 'android' as const, kind: 'emulator' as const };
    expect(reg.forTarget(androidTarget)).toBe(fakeSimUse);
    reg.close();
    expect(fakeBaguette.close).toHaveBeenCalled();
  }, 30_000);
});

describe('M3-DMN-01 workflow execution, outcome bridge and CLI integration', () => {
  it('fake agent reporting via registered wb_outcome_report tool + fake MobileVerifyPort + real JobRunner reach succeeded and persist run', async () => {
    const toolReports: Array<{ attemptId: string; outcome: string; isError: boolean }> = [];
    let rtRef: DaemonRuntime | null = null;
    const driver = new ScriptedDriver({
      mode: 'auto-report',
      reports: toolReports,
      onReport: async (attemptId: string, outcome: string) => {
        if (!rtRef?.m3Services) throw new Error('daemon not ready');
        const scope = createLocalOwnerCallerScope('fake-agent-report');
        return rtRef.m1Services.toolGateway.execute('wb_outcome_report', { attemptId, outcome, summary: `agent reports ${outcome}` }, {
          callerScope: scope,
          bindingContext: { bindingId: 'b_fake_agent', threadId: 'th_fake_agent' },
        });
      },
    });

    const mobileCalls: Array<{ jobKind?: string; commandRef?: string }> = [];
    const fakeMobileVerifyPort: MobileVerifyPort = {
      start: async (req: JobStepStartRequest) => {
        mobileCalls.push({ ...(req.jobKind !== undefined ? { jobKind: req.jobKind } : {}), ...(req.commandRef !== undefined ? { commandRef: req.commandRef } : {}) });
        return { executionId: req.executionId, status: 'succeeded', exitCode: 0, output: { fakeMobile: true } };
      },
      cancel: async () => ({ cancelled: true }),
      inspect: async () => ({ status: 'succeeded', exitCode: 0 }),
    };

    const rt = await bootDaemon({
      driver,
      m3: { ports: { mobileVerify: fakeMobileVerifyPort } },
    });
    rtRef = rt;
    const client = await connectClient(rt.socketPath);
    const cwd = makeTmp();

    const eventsSeen: Array<{ status: string; runId: string }> = [];
    const sub = await client.subscribe<{ status: string; runId: string }>('workflow.subscribe', { runId: 'wfr_e2e_happy_1' }, (ev) => {
      eventsSeen.push({ status: String(ev.status), runId: String(ev.runId) });
    });

    const started = await client.request<{ runId: string; status: string }>('workflow.start', {
      runId: 'wfr_e2e_happy_1',
      template: 'end-to-end',
      task: 'Implement feature end-to-end with mobile verification',
      cwd,
      commands: {
        'verify:static': [process.execPath, '-e', 'process.stdout.write("static ok\\n")'],
        'verify:full': [process.execPath, '-e', 'process.stdout.write("full ok\\n")'],
      },
    });
    expect(started.runId).toBe('wfr_e2e_happy_1');

    await waitUntil(() => eventsSeen.some((e) => e.status === 'succeeded'), 25_000, 'workflow.subscribe pushes succeeded event');
    await sub.unsubscribe();

    const finalStatus = await client.request<{
      status: string;
      completedNodeIds: string[];
      attempts: Array<{ nodeId: string; outcome: string | null }>;
    }>('workflow.status', { runId: started.runId });
    expect(finalStatus.status).toBe('succeeded');
    for (const expectedNode of [
      'intake', 'spec', 'plan', 'plan_critic', 'provision', 'write', 'static_gate',
      'mobile_build', 'mobile_ui_gate', 'full_regression', 'independent_review', 'delivery_prep',
    ]) {
      expect(finalStatus.completedNodeIds, `completed node ${expectedNode}`).toContain(expectedNode);
    }

    expect(mobileCalls.some((c) => c.jobKind === 'mobile_build' || c.commandRef === 'mobile:build')).toBe(true);
    expect(mobileCalls.some((c) => c.jobKind === 'mobile_verify' || c.commandRef === 'mobile:ui-gate')).toBe(true);
    expect(toolReports.length).toBeGreaterThanOrEqual(5);
    expect(toolReports.every((r) => !r.isError)).toBe(true);

    const dbRow = rt.db.prepare('SELECT status FROM workflow_runs WHERE id = ?').get(started.runId) as { status: string } | undefined;
    expect(dbRow?.status).toBe('succeeded');

    expect(eventsSeen[0]?.status).not.toBe('succeeded');
    expect(eventsSeen[eventsSeen.length - 1]?.status).toBe('succeeded');
  }, 45_000);

  it('human escalation gate opened via GatePort resolves through GatesService events and advances workflow to succeeded', async () => {
    let rtRef: DaemonRuntime | null = null;
    const driver = new ScriptedDriver({
      mode: 'auto-report',
      failWriteAndDiagnose: true,
      onReport: async (attemptId, outcome) => {
        if (!rtRef?.m3Services) throw new Error('rt not ready');
        return rtRef.m3Services.workflowManager.reportOutcome({ attemptId, outcome });
      },
    });
    const rt = await bootDaemon({ driver });
    rtRef = rt;
    const client = await connectClient(rt.socketPath);

    const started = await client.request<{ runId: string }>('workflow.start', {
      template: 'end-to-end',
      task: 'Trigger escalation gate flow',
      cwd: makeTmp(),
    });

    await waitUntil(async () => {
      const s = await client.request<{ currentNodeId?: string; status: string }>('workflow.status', { runId: started.runId });
      return s.currentNodeId === 'escalation_gate' && s.status === 'running';
    }, 15_000, 'workflow waiting at escalation_gate');

    const openGates = await rt.m2Services.gatesService.listGates({ status: 'open' });
    const wfGate = openGates.find((g) => g.gateKey.startsWith('milestone_escalation:escalation_gate:'));
    expect(wfGate, 'workflow escalation gate opened in GatesService').toBeTruthy();

    await rt.m2Services.gatesService.resolveGate({
      gateId: wfGate!.id,
      choice: 'accept_risk',
      actorPrincipalId: 'human-test-approver',
    });

    await waitUntil(async () => {
      const s = await client.request<{ status: string }>('workflow.status', { runId: started.runId });
      return s.status === 'succeeded';
    }, 15_000, 'workflow advanced after human gate accept_risk');

    const finalS = await client.request<{ status: string; completedNodeIds: string[] }>('workflow.status', { runId: started.runId });
    expect(finalS.status).toBe('succeeded');
    expect(finalS.completedNodeIds).toContain('delivery_prep');
  }, 40_000);

  it('workflow.pause/resume/cancel, workflow.reportOutcome RPC and non-workflow wb_outcome_report fallback all work over UDS', async () => {
    const driver = new ScriptedDriver({ mode: 'hold' });
    const rt = await bootDaemon({ driver });
    const client = await connectClient(rt.socketPath);
    const cwd = makeTmp();

    const started = await client.request<{ runId: string; status: string }>('workflow.start', {
      template: 'end-to-end',
      task: 'Manual hold flow',
      cwd,
    });
    expect(started.status).toBe('running');
    await waitUntil(async () => {
      const s = await client.request<{ currentNodeId?: string }>('workflow.status', { runId: started.runId });
      return s.currentNodeId === 'intake';
    }, 8_000, 'workflow at intake');

    const paused = await client.request<{ status: string }>('workflow.pause', { runId: started.runId, reason: 'test pause' });
    expect(paused.status).toBe('paused');
    const resumed = await client.request<{ status: string }>('workflow.resume', { runId: started.runId });
    expect(resumed.status).toBe('running');

    const stBefore = await client.request<{ attempts: Array<{ attemptId: string; nodeId: string; status: string }> }>('workflow.status', {
      runId: started.runId,
    });
    const intakeAtt = stBefore.attempts.find((a) => a.nodeId === 'intake' && a.status === 'running');
    expect(intakeAtt).toBeTruthy();

    const reported = await client.request<{ accepted: boolean }>('workflow.reportOutcome', {
      runId: started.runId,
      attemptId: intakeAtt!.attemptId,
      outcome: 'pass',
      output: { via: 'workflow.reportOutcome RPC' },
    });
    expect(reported.accepted).toBe(true);
    await waitUntil(async () => {
      const s = await client.request<{ currentNodeId?: string }>('workflow.status', { runId: started.runId });
      return s.currentNodeId === 'spec';
    }, 8_000, 'advanced to spec after RPC outcome report');

    const cancelled = await client.request<{ status: string }>('workflow.cancel', { runId: started.runId, reason: 'test cancel' });
    expect(cancelled.status).toBe('cancelled');

    // Non-workflow report still delegates to original context wb_outcome_report (writes outcome_report_requested event).
    const toolRes = await rt.m1Services.toolGateway.execute(
      'wb_outcome_report',
      {
        threadId: 'th_ctx_nonwf_bridge',
        attemptId: 'att_nonwf_ctx_1',
        outcome: 'completed',
        summary: 'reported outside workflow',
      },
      {
        callerScope: createLocalOwnerCallerScope('ctx-nonwf-test'),
        bindingContext: { bindingId: 'b_nonwf', threadId: 'th_ctx_nonwf_bridge' },
      },
    );
    expect(toolRes.isError).toBe(false);
    await waitUntil(() => {
      const row = rt.db.prepare("SELECT dedupe_key FROM events WHERE dedupe_key = ?").get('wb_outcome_report:att_nonwf_ctx_1:default');
      return Boolean(row);
    }, 5_000, 'context outcome_report_requested event persisted');
  }, 40_000);

  it('wb project detect/init/doctor and wb verify run/status/evidence/devices CLIs work end-to-end with pure JSON stdout', async () => {
    const rt = await bootDaemon({
      m3: { detectRunner: async () => ({ exitCode: 1, stdout: '', stderr: 'no xcode probe' }) },
    });
    const repoDir = makeTmp();
    initCleanRepo(repoDir);
    fs.writeFileSync(path.join(repoDir, 'package.json'), JSON.stringify({ name: 'cli-proj' }));
    const sockArgs = ['--socket', rt.socketPath, '--no-spawn'];

    const det = await runWbCliAsync(['project', 'detect', '--repo', repoDir, '--json', ...sockArgs]);
    expect(det.status, det.stdout + det.stderr).toBe(0);
    expect(JSON.parse(det.stdout.trim())).toHaveProperty('profile');

    const init1 = await runWbCliAsync(['project', 'init', '--repo', repoDir, '--json', ...sockArgs]);
    expect(init1.status, init1.stdout + init1.stderr).toBe(0);
    const p1 = JSON.parse(init1.stdout.trim()) as { written: boolean; path: string };
    expect(p1.written).toBe(true);
    expect(fs.existsSync(p1.path)).toBe(true);
    const cfgAfter1 = fs.readFileSync(p1.path, 'utf8');
    expect(cfgAfter1).toContain('profile');

    const init2 = await runWbCliAsync(['project', 'init', '--repo', repoDir, '--json', ...sockArgs]);
    expect(init2.status).toBe(0);
    expect((JSON.parse(init2.stdout.trim()) as { written: boolean }).written).toBe(false);
    expect(fs.readFileSync(p1.path, 'utf8')).toBe(cfgAfter1);

    const doc = await runWbCliAsync(['project', 'doctor', '--repo', repoDir, '--json', ...sockArgs]);
    expect(doc.status, doc.stdout + doc.stderr).toBe(0);
    expect((JSON.parse(doc.stdout.trim()) as { ok: boolean }).ok).toBe(true);

    const treeHash = 'cli_tree_hash_0001';
    const argvJson = JSON.stringify([process.execPath, '-e', 'process.stdout.write("verify ok\\n")']);
    const vr = await runWbCliAsync([
      'verify', 'run', '--platform', 'ios', '--repo', repoDir, '--argv-json', argvJson, '--tree-hash', treeHash, '--json', ...sockArgs,
    ]);
    expect(vr.status, vr.stdout + vr.stderr).toBe(0);
    const vState = JSON.parse(vr.stdout.trim()) as { runId: string; status: string; treeHash: string; summary?: string };
    expect(vState.status).toBe('passed');
    expect(vState.treeHash).toBe(treeHash);
    expect(vState.summary).toContain('EvidencePack');

    const vst = await runWbCliAsync(['verify', 'status', vState.runId, '--json', ...sockArgs]);
    expect(vst.status).toBe(0);
    expect((JSON.parse(vst.stdout.trim()) as { status: string }).status).toBe('passed');

    const vev = await runWbCliAsync(['verify', 'evidence', '--tree-hash', treeHash, '--json', ...sockArgs]);
    expect(vev.status).toBe(0);
    expect((JSON.parse(vev.stdout.trim()) as { evidence: unknown[] }).evidence.length).toBeGreaterThanOrEqual(1);

    const vdev = await runWbCliAsync(['verify', 'devices', '--json', ...sockArgs]);
    expect(vdev.status).toBe(0);
    expect(Array.isArray((JSON.parse(vdev.stdout.trim()) as { devices: unknown[] }).devices)).toBe(true);

    const vIosNoWait = await runWbCliAsync([
      'verify', 'ios', '--repo', repoDir, '--argv-json', argvJson, '--no-wait', '--json', ...sockArgs,
    ]);
    expect(vIosNoWait.status, vIosNoWait.stdout + vIosNoWait.stderr).toBe(0);
    expect((JSON.parse(vIosNoWait.stdout.trim()) as { runId: string }).runId).toMatch(/^vr_/);

    const vAndroid = await runWbCliAsync([
      'verify', 'android', '--repo', repoDir, '--argv-json', argvJson, '--json', ...sockArgs,
    ]);
    expect(vAndroid.status, vAndroid.stdout + vAndroid.stderr).toBe(0);
    expect((JSON.parse(vAndroid.stdout.trim()) as { status: string }).status).toBe('passed');
  }, 90_000);

  it('wb workflow run/status/watch and pause/resume/cancel CLIs work over UDS', async () => {
    let autoRtRef: DaemonRuntime | undefined;
    const autoRt = await bootDaemon({
      driver: new ScriptedDriver({
        mode: 'auto-report',
        onReport: async (attemptId, outcome) => {
          if (!autoRtRef?.m3Services) throw new Error('autoRt not ready');
          return autoRtRef.m3Services.workflowManager.reportOutcome({ attemptId, outcome });
        },
      }),
      m3: { defaultDriverKind: 'omp-rpc' },
    });
    autoRtRef = autoRt;
    const cwd = makeTmp();
    const commandsJson = JSON.stringify({
      'verify:static': [process.execPath, '-e', 'process.exit(0)'],
      'verify:full': [process.execPath, '-e', 'process.exit(0)'],
      'mobile:build': [process.execPath, '-e', 'process.exit(0)'],
      'mobile:ui-gate': [process.execPath, '-e', 'process.exit(0)'],
    });
    const aSock = ['--socket', autoRt.socketPath, '--no-spawn'];

    const runRes = await runWbCliAsync(['workflow', 'run', '--template', 'end-to-end', '--task', 'CLI workflow happy path', '--cwd', cwd, '--commands-json', commandsJson, '--json', ...aSock]);
    expect(runRes.status, runRes.stdout + runRes.stderr).toBe(0);
    const runParsed = JSON.parse(runRes.stdout.trim()) as { runId: string; status: string };
    expect(runParsed.runId).toBeTruthy();

    const stRes = await runWbCliAsync(['workflow', 'status', runParsed.runId, '--json', ...aSock]);
    expect(stRes.status).toBe(0);
    expect(JSON.parse(stRes.stdout.trim())).toHaveProperty('status');

    const watchRes = await runWbCliAsync(['workflow', 'watch', runParsed.runId, '--json', '--timeout-ms', '25000', ...aSock]);
    expect(watchRes.status, watchRes.stdout + watchRes.stderr).toBe(0);
    const lines = watchRes.stdout.trim().split('\n').filter(Boolean);
    expect(lines.length).toBeGreaterThan(0);
    const lastEv = JSON.parse(lines[lines.length - 1]) as { status: string; runId: string };
    expect(lastEv.status).toBe('succeeded');
    expect(lastEv.runId).toBe(runParsed.runId);

    // Separate hold-mode daemon for pause/resume/cancel CLI subcommands.
    const holdRt = await bootDaemon({ driver: new ScriptedDriver({ mode: 'hold' }) });
    const hSock = ['--socket', holdRt.socketPath, '--no-spawn'];
    const runHold = await runWbCliAsync(['workflow', 'run', '--task', 'hold cli flow', '--cwd', cwd, '--json', ...hSock]);
    expect(runHold.status, runHold.stdout + runHold.stderr).toBe(0);
    const holdId = (JSON.parse(runHold.stdout.trim()) as { runId: string }).runId;

    const pRes = await runWbCliAsync(['workflow', 'pause', holdId, '--json', ...hSock]);
    expect(pRes.status, pRes.stdout + pRes.stderr).toBe(0);
    expect((JSON.parse(pRes.stdout.trim()) as { status: string }).status).toBe('paused');

    const rRes = await runWbCliAsync(['workflow', 'resume', holdId, '--json', ...hSock]);
    expect(rRes.status, rRes.stdout + rRes.stderr).toBe(0);
    expect((JSON.parse(rRes.stdout.trim()) as { status: string }).status).toBe('running');

    const cRes = await runWbCliAsync(['workflow', 'cancel', holdId, '--json', ...hSock]);
    expect(cRes.status, cRes.stdout + cRes.stderr).toBe(0);
    expect((JSON.parse(cRes.stdout.trim()) as { status: string }).status).toBe('cancelled');
  }, 90_000);
});

describe('M3-DMN-01 policy gating, migration snapshot and adapter units', () => {
  it('JobStepRunnerPort enforces PolicyEngine deny and ask_user strict modes and runs allowed commands without shell', async () => {
    const jobRunner = new JobRunner({ spoolDir: path.join(makeTmp(), 'spool') });
    try {
      const denyPort = createJobStepRunnerPort({
        jobRunner,
        policyEngine: { evaluate: () => ({ decision: 'deny', reasonCode: 'test_policy_block' }) as never },
      });
      const denied = await denyPort.start({
        runId: 'r1', nodeId: 'n1', attemptId: 'a1', executionId: 'e_deny', jobKind: 'verify', argv: [process.execPath, '-e', 'process.exit(0)'], cwd: makeTmp(),
      });
      expect(denied.status).toBe('failed');
      expect(denied.exitCode).toBe(126);

      const askPort = createJobStepRunnerPort({
        jobRunner,
        policyEngine: { evaluate: () => ({ decision: 'ask_user', reasonCode: 'medium_risk_shell_requires_approval' }) as never },
        autoApproveMediumRiskJobs: false,
      });
      const asked = await askPort.start({
        runId: 'r1', nodeId: 'n1', attemptId: 'a2', executionId: 'e_ask', jobKind: 'verify', argv: [process.execPath, '-e', 'process.exit(0)'], cwd: makeTmp(),
      });
      expect(asked.status).toBe('failed');
      expect(asked.exitCode).toBe(126);

      const allowPort = createJobStepRunnerPort({
        jobRunner,
        policyEngine: { evaluate: () => ({ decision: 'allow', reasonCode: 'ok' }) as never },
      });
      const started = await allowPort.start({
        runId: 'r1', nodeId: 'n1', attemptId: 'a3', executionId: 'e_ok', jobKind: 'verify', commandRef: 'verify:static',
        context: { commands: { 'verify:static': [process.execPath, '-e', 'process.exit(0)'] } }, cwd: makeTmp(),
      });
      expect(started.status).toBe('running');
      const waited = await allowPort.wait('e_ok');
      expect(waited.exitCode).toBe(0);
      expect(waited.status).toBe('succeeded');
    } finally {
      await jobRunner.terminateAllActive().catch(() => undefined);
    }
  }, 30_000);

  it('snapshotBeforePendingMigrations takes snapshot only for non-empty DB with pending migrations', async () => {
    const root = makeTmp();
    const db = openDatabase(path.join(root, 'nonempty.db'));
    dbs.push(db);
    runMigrations(db);
    db.prepare('DELETE FROM schema_migrations WHERE version >= 3').run();
    db.exec('CREATE TABLE demo_existing_row(id TEXT PRIMARY KEY);');
    const stateDir = path.join(root, 'state');
    const artifactsDir = path.join(root, 'cas');
    fs.mkdirSync(stateDir, { recursive: true });
    fs.mkdirSync(artifactsDir, { recursive: true });

    const res = await snapshotBeforePendingMigrations(db, { stateDir, artifactsDir });
    expect(res.snapshotted).toBe(true);
    expect(res.pendingVersions.length).toBeGreaterThan(0);
    expect(res.pendingVersions.every((v) => v >= 3)).toBe(true);
    expect(res.snapshotDir).toBeTruthy();
    expect(fs.existsSync(path.join(res.snapshotDir!, 'workbench.db'))).toBe(true);

    const freshDb = openDatabase(path.join(root, 'fresh.db'));
    dbs.push(freshDb);
    const resFresh = await snapshotBeforePendingMigrations(freshDb, { stateDir, artifactsDir });
    expect(resFresh.snapshotted).toBe(false);
  }, 30_000);
});
