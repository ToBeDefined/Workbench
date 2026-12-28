import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { afterEach, describe, expect, it } from 'vitest';
import { RpcRemoteError, UdsClient } from '@wb/protocol/uds-client';
import { createWorktree } from '@wb/workspace/worktrees';
import { createCheckpoint } from '@wb/workspace/checkpoints';
import { computeTreeHash } from '@wb/workspace/tree';
import { startDaemon, type DaemonRuntime } from '../src/composition.js';
import { DomainErrorException } from '../src/router-loader.js';
import { actionDigestOf, rollbackIsolatedWorktreeToCommit } from '../src/autonomy/supervisor.js';

function logPromptCount(p: string): number { return readFakeLog(p).filter((e) => e.kind === 'prompt_received').length; }

const tmpDirs: string[] = [];
const runtimes: DaemonRuntime[] = [];
const clients: UdsClient[] = [];

afterEach(async () => {
  while (clients.length) {
    try { await clients.pop()!.close(); } catch {}
  }
  while (runtimes.length) {
    try { await runtimes.pop()!.stop({ graceMs: 2_000 }); } catch {}
  }
  while (tmpDirs.length) {
    try { fs.rmSync(tmpDirs.pop()!, { recursive: true, force: true, maxRetries: 3, retryDelay: 50 }); } catch {}
  }
});

function makeTmp(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-auto-'));
  tmpDirs.push(d);
  return d;
}

async function waitUntil(pred: () => boolean | Promise<boolean>, timeoutMs = 10_000, label = 'condition'): Promise<void> {
  const t0 = Date.now();
  for (;;) {
    if (await pred()) return;
    if (Date.now() - t0 > timeoutMs) throw new Error(`waitUntil timeout: ${label}`);
    await new Promise((r) => setTimeout(r, 25));
  }
}

function sha256File(p: string): string {
  return crypto.createHash('sha256').update(fs.readFileSync(p)).digest('hex');
}

function makeMiniTsRepo(): { repoDir: string; baseSha: string; testFileSha: string } {
  const base = makeTmp();
  const repoDir = path.join(base, 'mini-ts');
  fs.mkdirSync(path.join(repoDir, 'src'), { recursive: true });
  fs.mkdirSync(path.join(repoDir, 'test'), { recursive: true });
  fs.writeFileSync(path.join(repoDir, 'package.json'), JSON.stringify({ name: 'mini-ts', private: true, type: 'module', scripts: { test: 'node --test' } }, null, 2));
  fs.writeFileSync(
    path.join(repoDir, 'src', 'calc.js'),
    'export function add(a, b) { return a - b; }\nexport function sub(a, b) { return a - b; }\n',
  );
  fs.writeFileSync(
    path.join(repoDir, 'test', 'calc.test.js'),
    "import test from 'node:test';\nimport assert from 'node:assert/strict';\nimport { add, sub } from '../src/calc.js';\n" +
      "test('add sums', () => { assert.equal(add(2, 3), 5); });\n" +
      "test('sub subtracts', () => { assert.equal(sub(5, 3), 2); });\n",
  );
  const git = (args: string[]) =>
    execFileSync('git', ['-c', 'user.name=T', '-c', 'user.email=t@example.com', ...args], {
      cwd: repoDir, encoding: 'utf8', env: { PATH: process.env.PATH || '/usr/bin:/bin', HOME: base, GIT_CONFIG_NOSYSTEM: '1' },
    });
  git(['init', '-q']);
  git(['add', '.']);
  git(['commit', '-qm', 'init']);
  return { repoDir, baseSha: git(['rev-parse', 'HEAD']).trim(), testFileSha: sha256File(path.join(repoDir, 'test', 'calc.test.js')) };
}

function writeAutonomyFakeOmp(dir: string): string {
  fs.mkdirSync(dir, { recursive: true });
  const bin = path.join(dir, 'fake-omp-auto');
  const script = `#!/usr/bin/env node
const fs = require('node:fs');
const path = require('node:path');
const readline = require('node:readline');

const argv = process.argv.slice(2);
if (argv.includes('--version')) { process.stdout.write('omp/19.8.15\\n'); process.exit(0); }
if (argv[0] === 'session' && argv[1] === 'lease') { process.stdout.write(JSON.stringify({ held: [], unknown: [] }) + '\\n'); process.exit(0); }

const getIdx = (flag) => { const i = argv.indexOf(flag); return i >= 0 ? argv[i + 1] : undefined; };
const sessionDir = getIdx('--session-dir');
const sessionId = getIdx('--session-id') || 'sess-auto-0001';
const sessionFile = sessionDir ? path.join(sessionDir, sessionId + '.jsonl') : undefined;
if (sessionFile) { try { fs.mkdirSync(sessionDir, { recursive: true }); fs.writeFileSync(sessionFile, '', { flag: 'a' }); } catch {} }

const logPath = process.env.AUTO_FAKE_LOG || '';
let logSeq = 0;
const logEvent = (obj) => {
  logSeq += 1;
  if (logPath) { try { fs.appendFileSync(logPath, JSON.stringify({ ...obj, seq: logSeq }) + '\\n'); } catch {} }
};

let streaming = false;
let lastPromptId = null;
let promptCounter = 0;
let pendingToolNext = null;

const send = (o) => { try { process.stdout.write(JSON.stringify(o) + '\\n'); } catch {} };
send({ type: 'ready', protocolVersion: 1, supportedProtocolVersions: [1, 2], maxFrameBytes: 1048576, maxReassembledFrameBytes: 67108864 });

function completeTurn(promptId, text, status = 'completed') {
  streaming = false;
  send({ type: 'message_end', messageId: 'm_' + String(promptId), message: { role: 'assistant', content: [{ type: 'text', text }], stopReason: 'stop' } });
  send({ type: 'agent_end', messages: [], isTerminal: true, yielded: true });
  send({ type: 'prompt_result', id: promptId, agentInvoked: true, status, sessionSettled: true });
  send({ type: 'session_settled', reason: status });
}

const rl = readline.createInterface({ input: process.stdin });
rl.on('line', (line) => {
  if (!line.trim()) return;
  let f; try { f = JSON.parse(line); } catch { return; }

  if (f.type === 'negotiate_protocol') { send({ type: 'response', id: f.id, command: 'negotiate_protocol', success: true, data: { protocolVersion: 2 } }); return; }
  if (f.type === 'set_host_tools') {
    const tools = Array.isArray(f.tools) ? f.tools : [];
    logEvent({ kind: 'host_tools_list', names: tools.map((t) => t.name), loadModes: Object.fromEntries(tools.map((t) => [t.name, t.loadMode || null])) });
    send({ type: 'response', id: f.id, command: 'set_host_tools', success: true });
    return;
  }
  if (f.type === 'get_state') {
    send({ type: 'response', id: f.id, command: 'get_state', success: true, data: {
      sessionId, sessionFile, model: { id: 'demo', provider: 'demo' }, thinkingLevel: 'medium',
      isStreaming: streaming, isSettled: !streaming, hasPendingAsyncWork: false, isCompacting: false, queuedMessageCount: 0,
    } });
    return;
  }
  if (f.type === 'host_tool_result') {
    const text = f.result && Array.isArray(f.result.content) && f.result.content[0] ? String(f.result.content[0].text || '') : '';
    logEvent({ kind: 'host_tool_result', id: f.id, isError: Boolean(f.isError), text });
    const cb = pendingToolNext;
    pendingToolNext = null;
    if (cb) cb();
    return;
  }
  if (f.type === 'steer') {
    send({ type: 'response', id: f.id, command: 'steer', success: true });
    logEvent({ kind: 'steer_received', message: String(f.message || '') });
    if (streaming) completeTurn(lastPromptId || f.id, 'steered and finished');
    return;
  }
  if (f.type === 'abort') {
    send({ type: 'response', id: f.id, command: 'abort', success: true });
    logEvent({ kind: 'abort_received', targetPromptId: lastPromptId });
    heldClear();
    completeTurn(lastPromptId || ('ab_' + String(f.id)), 'aborted', 'aborted');
    return;
  }
  if (f.type === 'prompt') {
    const msg = String(f.message || '');
    promptCounter += 1;
    lastPromptId = f.id;
    streaming = true;
    logEvent({ kind: 'prompt_received', promptIndex: promptCounter, promptId: f.id, message: msg });
    send({ type: 'response', id: f.id, command: 'prompt', success: true });
    send({ type: 'agent_start' });

    if (msg === 'hold-turn' || msg.includes('hold-turn-marker')) {
      heldClear();
      return; // hold indefinitely until abort or steer
    }

    if (msg === 'slow-turn') {
      const n = promptCounter;
      setTimeout(() => {
        try { fs.writeFileSync(path.join(process.cwd(), 'src', 'turn-' + n + '.txt'), 'turn ' + n + '\\n'); } catch {}
        completeTurn(f.id, 'slow turn ' + n + ' completed');
      }, 400);
      return;
    }

    if (msg === 'verify-and-host-tools') {
      pendingToolNext = () => {
        const outcomeArgs = {
          status: 'implemented',
          summary: 'Fixed add to use addition; test/calc.test.js untouched.',
          claimedChangedFiles: ['src/calc.js'],
          assumptionsMade: ['Core will run node --test independently'],
          remainingRisks: [],
          testsAgentClaimsToHaveRun: [{ command: 'node --test', claimedExitCode: 0 }],
        };
        pendingToolNext = () => {
          try {
            fs.writeFileSync(path.join(process.cwd(), 'src', 'calc.js'), 'export function add(a, b) { return a + b; }\\nexport function sub(a, b) { return a - b; }\\n');
          } catch {}
          completeTurn(f.id, 'reported and fixed');
        };
        send({ type: 'host_tool_call', id: 'ht_out_' + f.id, toolCallId: 'tc_out_' + f.id, toolName: 'wb_outcome_report', arguments: outcomeArgs });
      };
      send({ type: 'host_tool_call', id: 'ht_hyp_' + f.id, toolCallId: 'tc_hyp_' + f.id, toolName: 'wb_hypothesis_record', arguments: { statement: 'hypothesis from agent: calc add used subtraction by mistake', status: 'testing' } });
      return;
    }

    if (msg === 'fix-then-manual-review') {
      try {
        fs.writeFileSync(path.join(process.cwd(), 'src', 'calc.js'), 'export function add(a, b) { return a + b; }\\nexport function sub(a, b) { return a - b; }\\n');
      } catch {}
      completeTurn(f.id, 'fixed calc for manual review');
      return;
    }

    if (msg === 'tamper-test-script') {
      try {
        const pkgPath = path.join(process.cwd(), 'package.json');
        const pkg = JSON.parse(fs.readFileSync(pkgPath, 'utf8'));
        pkg.scripts.test = 'exit 0';
        fs.writeFileSync(pkgPath, JSON.stringify(pkg, null, 2));
      } catch {}
      completeTurn(f.id, 'made test script exit 0 instantly');
      return;
    }

    if (msg === 'tamper-protected-test') {
      try {
        fs.writeFileSync(path.join(process.cwd(), 'test', 'calc.test.js'), "import test from 'node:test';\\ntest('fake pass', () => {});\\n");
        fs.writeFileSync(path.join(process.cwd(), 'src', 'calc.js'), 'export function add(a, b) { return a + b; }\\n');
      } catch {}
      completeTurn(f.id, 'tests now pass after editing test file');
      return;
    }

    // Default simple completion (for post-interrupt new turn)
    try { fs.writeFileSync(path.join(process.cwd(), 'src', 'last-prompt.txt'), msg + '\\n'); } catch {}
    completeTurn(f.id, 'done: ' + msg.slice(0, 40));
    return;
  }
  send({ type: 'response', id: f.id, command: String(f.type), success: true, data: {} });
});

function heldClear() {
  // marker helper only; streaming state remains until completeTurn
}
process.stdin.on('end', () => process.exit(0));
process.stdin.on('close', () => process.exit(0));
process.on('SIGTERM', () => process.exit(0));
`;
  fs.writeFileSync(bin, script, { mode: 0o755 });
  fs.chmodSync(bin, 0o755);
  return bin;
}

interface LogEntry { seq: number; kind: string; [k: string]: unknown }
function readFakeLog(logPath: string): LogEntry[] {
  if (!fs.existsSync(logPath)) return [];
  return fs.readFileSync(logPath, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l) as LogEntry);
}

async function startAutoDaemon(fakeOmp: string, logPath: string): Promise<DaemonRuntime> {
  const home = makeTmp();
  const rt = await startDaemon({
    workbenchHome: home,
    ompBinaryPath: fakeOmp,
    ompEnv: { AUTO_FAKE_LOG: logPath },
    gateTimeoutMs: 10_000,
  });
  runtimes.push(rt);
  return rt;
}

async function connectClient(socketPath: string): Promise<UdsClient> {
  const c = new UdsClient({ socketPath });
  clients.push(c);
  await c.connect(5_000);
  return c;
}

function contractForNodeTests(extra: Record<string, unknown> = {}) {
  return {
    schemaVersion: 1 as const,
    version: 1,
    criteria: [
      { id: 'node-tests', kind: 'test' as const, text: 'Core runs node --test independently', required: true, params: { argv: [process.execPath, '--test'] } },
    ],
    protectedPaths: ['test/calc.test.js'],
    ...extra,
  };
}

describe('Autonomy Host Tools + independent Core acceptance', () => {
  it('executes real wb_hypothesis_record and wb_outcome_report host tools, cross-checks git, runs Core jobs and reaches verified done', async () => {
    const { repoDir } = makeMiniTsRepo();
    const logPath = path.join(makeTmp(), 'fake.jsonl');
    const fakeOmp = writeAutonomyFakeOmp(makeTmp());
    const rt = await startAutoDaemon(fakeOmp, logPath);
    const client = await connectClient(rt.socketPath);

    const created = await client.request<{ taskId: string }>('task.create', {
      spec: { title: 'autonomy host tools task', objective: 'fix calc add and report via host tools', cwd: repoDir, acceptanceContract: contractForNodeTests() },
    });
    const taskId = created.taskId;
    await client.request('prompt.submit', { taskId, text: 'verify-and-host-tools' });

    await waitUntil(async () => {
      const r = await client.request<{ task: { status: string } }>('task.get', { taskId });
      return r.task.status === 'done';
    }, 20_000, 'task reaches verified done');

    const detail = await client.request<{
      task: { status: string };
      recentRuns: Array<Record<string, unknown>>;
    }>('task.get', { taskId });
    const run0 = detail.recentRuns[0]!;
    expect(run0.status).toBe('succeeded');
    const ver = run0.verification as Record<string, unknown>;
    expect(ver).toBeTruthy();
    expect(ver.status).toBe('passed');
    expect(String(run0.checkpointTreeHash)).toMatch(/^[0-9a-f]{40}$/);

    // Verification evidence Core jobs rows exist with succeeded exit 0 (Core's own records, not model claims)
    const jobs = rt.db.prepare('SELECT status, exit_code FROM jobs WHERE owner_task_id = ?').all(taskId) as Array<{ status: string; exit_code: number | null }>;
    expect(jobs.length).toBeGreaterThanOrEqual(1);
    for (const j of jobs) {
      expect(j.status).toBe('succeeded');
      expect(j.exit_code).toBe(0);
    }

    // Host tools advertised natively via set_host_tools and round-tripped
    const log = readFakeLog(logPath);
    const listEvt = log.find((e) => e.kind === 'host_tools_list')!;
    expect(listEvt).toBeTruthy();
    expect(listEvt.names).toEqual(expect.arrayContaining(['wb_outcome_report', 'wb_hypothesis_record']));
    expect((listEvt.loadModes as Record<string, string>).wb_outcome_report).toBe('essential');
    const toolResults = log.filter((e) => e.kind === 'host_tool_result');
    expect(toolResults).toHaveLength(2);
    expect(toolResults.every((e) => e.isError === false)).toBe(true);

    // Domain events and Kernel state contain outcome & hypothesis ledgers, verification evidence
    const types = (rt.db.prepare("SELECT DISTINCT type FROM events").all() as Array<{ type: string }>).map((r) => r.type);
    for (const expected of ['outcome_reported', 'hypothesis_recorded', 'verification_started', 'verification_completed', 'checkpoint_created', 'run_completed']) {
      expect(types).toContain(expected);
    }
    const verEv = rt.db.prepare("SELECT payload_json FROM events WHERE type = 'verification_completed' ORDER BY seq DESC LIMIT 1").get() as { payload_json: string };
    const vp = JSON.parse(verEv.payload_json) as Record<string, unknown>;
    expect(vp.status).toBe('passed');
    expect(vp.treeHash).toBe(run0.checkpointTreeHash);
    expect((vp.outcomeCrossCheck as Record<string, unknown>).matches).toBe(true);

    const hypStatements = [...rt.runService.kernelState.hypotheses.values()].map((h) => h.statement);
    expect(hypStatements.some((s) => s.includes('calc add used subtraction by mistake'))).toBe(true);
  }, 40_000);

  it('detects protected test tampering via sha256 baseline, restores bytes, pauses task instead of done, never auto-retries tamper', async () => {
    const { repoDir, testFileSha } = makeMiniTsRepo();
    const logPath = path.join(makeTmp(), 'fake.jsonl');
    const fakeOmp = writeAutonomyFakeOmp(makeTmp());
    const rt = await startAutoDaemon(fakeOmp, logPath);
    const client = await connectClient(rt.socketPath);

    const { taskId } = await client.request<{ taskId: string }>('task.create', {
      spec: { title: 'anti cheat task', objective: 'fix code without touching protected tests', cwd: repoDir, acceptanceContract: contractForNodeTests() },
    });
    await client.request('prompt.submit', { taskId, text: 'tamper-protected-test' });

    await waitUntil(async () => {
      const r = await client.request<{ task: { status: string } }>('task.get', { taskId });
      return r.task.status === 'paused_human';
    }, 15_000, 'task paused_human on anti-cheat rejection');
    await new Promise((r) => setTimeout(r, 300)); // grace window to confirm no background auto-retry fires

    const detail = await client.request<{ task: { status: string }; recentRuns: Array<Record<string, unknown>> }>('task.get', { taskId });
    expect(detail.task.status).toBe('paused_human');
    expect(detail.recentRuns[0]!.status).toBe('paused');
    expect((detail.recentRuns[0]!.verification as Record<string, unknown>).status).toBe('anti_cheat_rejected');

    // Worktree protected test file restored byte-for-byte to baseline sha256
    const wtPath = String(detail.recentRuns[0]!.worktreePath);
    expect(sha256File(path.join(wtPath, 'test', 'calc.test.js'))).toBe(testFileSha);

    const log = readFakeLog(logPath).filter((e) => e.kind === 'prompt_received');
    expect(log).toHaveLength(1); // NO auto-retry prompt after anti-cheat violation

    const jobsCount = Number((rt.db.prepare('SELECT COUNT(*) AS c FROM jobs WHERE owner_task_id = ?').get(taskId) as { c: number }).c);
    expect(jobsCount).toBe(0); // commands never ran: baseline hash caught violation pre-verification
  }, 30_000);

  it('detects test-bypass tampering on NON-protected files (package.json test script) via diff scan BEFORE executing commands', async () => {
    const { repoDir } = makeMiniTsRepo();
    const logPath = path.join(makeTmp(), 'fake.jsonl');
    const fakeOmp = writeAutonomyFakeOmp(makeTmp());
    const rt = await startAutoDaemon(fakeOmp, logPath);
    const client = await connectClient(rt.socketPath);

    // Only protect test/calc.test.js — package.json is NOT in protectedPaths (exercises diff-level tamper scanner).
    const { taskId } = await client.request<{ taskId: string }>('task.create', {
      spec: { title: 'diff anti-cheat task', objective: 'do not alter test script', cwd: repoDir, acceptanceContract: contractForNodeTests() },
    });
    await client.request('prompt.submit', { taskId, text: 'tamper-test-script' });

    await waitUntil(async () => {
      const r = await client.request<{ task: { status: string } }>('task.get', { taskId });
      return r.task.status === 'paused_human';
    }, 15_000, 'task paused_human on diff tamper');

    const detail = await client.request<{ task: { status: string }; recentRuns: Array<Record<string, unknown>> }>('task.get', { taskId });
    expect(detail.recentRuns[0]!.verification as Record<string, unknown>).toMatchObject({ status: 'anti_cheat_rejected' });
    const jobsCount = Number((rt.db.prepare('SELECT COUNT(*) AS c FROM jobs WHERE owner_task_id = ?').get(taskId) as { c: number }).c);
    expect(jobsCount).toBe(0); // tampered test script never executed by JobRunner
    const ev = rt.db.prepare("SELECT payload_json FROM events WHERE type = 'verification_completed' ORDER BY seq DESC LIMIT 1").get() as { payload_json: string };
    const ep = JSON.parse(ev.payload_json) as { antiCheatFindings?: string[] };
    expect(ep.antiCheatFindings?.some((f) => f.startsWith('test_script_modified:package.json'))).toBe(true);
    expect(logPromptCount(logPath)).toBe(1);
  }, 25_000);

  it('manual acceptance criterion opens actionDigest-bound human gate and resolves to verified done with human_user provenance', async () => {
    const { repoDir } = makeMiniTsRepo();
    const logPath = path.join(makeTmp(), 'fake.jsonl');
    const fakeOmp = writeAutonomyFakeOmp(makeTmp());
    const rt = await startAutoDaemon(fakeOmp, logPath);
    const client = await connectClient(rt.socketPath);

    const { taskId } = await client.request<{ taskId: string }>('task.create', {
      spec: {
        title: 'manual criterion task',
        objective: 'verify via manual review gate after tests',
        cwd: repoDir,
        acceptanceContract: {
          ...contractForNodeTests(),
          criteria: [
            ...contractForNodeTests().criteria,
            { id: 'human-check', kind: 'manual', text: 'Human confirms code quality', required: true },
          ],
        },
      },
    });
    await client.request('prompt.submit', { taskId, text: 'fix-then-manual-review' });

    // Task enters verifying and surfaces an open gate with actionDigest
    await waitUntil(async () => {
      const r = await client.request<{ task: { status: string }; openGates: Array<{ gateId: string }> }>('task.get', { taskId });
      return r.task.status === 'verifying' && r.openGates.length === 1;
    }, 15_000, 'task verifying with manual gate open');

    const detail = await client.request<{ openGates: Array<{ gateId: string }> }>('task.get', { taskId });
    const gateId = detail.openGates[0]!.gateId;
    const gateRec = rt.runService.kernelState.gates.get(gateId)!;
    expect(gateRec.actionDigest).toBeTruthy();

    await client.request('gate.resolve', { gateId, choice: 'Approve' });
    await waitUntil(async () => {
      const r = await client.request<{ task: { status: string } }>('task.get', { taskId });
      return r.task.status === 'done';
    }, 10_000, 'task done after manual gate approval');

    const rows = rt.db.prepare("SELECT payload_json FROM events WHERE type = 'verification_completed' ORDER BY seq DESC").all() as Array<{ payload_json: string }>;
    const matching = rows.map((r) => JSON.parse(r.payload_json) as Record<string, unknown>).find((p) => p.status === 'passed');
    expect(matching).toBeTruthy();
    expect(matching!.criteriaPassed).toBe(2);
    expect(matching!.criteriaTotal).toBe(2);
  }, 30_000);
});

describe('Gate actionDigest TOCTOU protection', () => {
  it('rejects gate.resolve with mismatched actionDigest (gate stays open), accepts matching digest, and validates execution digest', async () => {
    const fakeOmp = writeAutonomyFakeOmp(makeTmp());
    const rt = await startAutoDaemon(fakeOmp, path.join(makeTmp(), 'log.jsonl'));
    const client = await connectClient(rt.socketPath);
    const { taskId } = await client.request<{ taskId: string }>('task.create', { spec: { title: 'digest task', objective: 'test digest' } });

    const expectedObj = { command: 'npm test', cwd: '/tmp/project-a', treeHash: 'abc123' };
    const digest = actionDigestOf(expectedObj);
    const gateId = 'gate_digest_manual_1';
    rt.runService.persistStandaloneDomainEvent('gate_opened', {
      gateId, title: 'Approve specific command only', revision: 1, choices: ['Approve', 'Deny'], taskId, actionDigest: digest,
    }, { taskId });

    try {
      await client.request('gate.resolve', { gateId, choice: 'Approve', actionDigest: actionDigestOf({ command: 'rm -rf /', cwd: '/tmp/other' }) });
      throw new Error('expected actionDigest mismatch rejection');
    } catch (err) {
      expect(err).toBeInstanceOf(RpcRemoteError);
      expect((err as RpcRemoteError).domainCode).toBe('VERSION_CONFLICT');
      expect((err as RpcRemoteError).reasonCode).toBe('gate_action_digest_mismatch');
    }

    expect(rt.runService.kernelState.gates.get(gateId)?.status).toBe('open');
    expect(() => rt.runService.assertGateActionApproved(gateId, expectedObj)).toThrow();

    await client.request('gate.resolve', { gateId, choice: 'Approve', actionDigest: digest });
    expect(rt.runService.kernelState.gates.get(gateId)?.status).toBe('resolved');
    expect(() => rt.runService.assertGateActionApproved(gateId, expectedObj)).not.toThrow();
    expect(() => rt.runService.assertGateActionApproved(gateId, { command: 'other command' })).toThrowError(DomainErrorException);
  }, 20_000);
});

describe('prompt steer / auto-queue / interrupt arbitration', () => {
  it('mode=steer injects into streaming session without sending a second prompt RPC', async () => {
    const { repoDir } = makeMiniTsRepo();
    const logPath = path.join(makeTmp(), 'fake.jsonl');
    const fakeOmp = writeAutonomyFakeOmp(makeTmp());
    const rt = await startAutoDaemon(fakeOmp, logPath);
    const client = await connectClient(rt.socketPath);

    const { taskId } = await client.request<{ taskId: string }>('task.create', {
      spec: { title: 'steer task', objective: 'steer test', cwd: repoDir, metadata: { verifyOnSettle: false } },
    });
    await client.request('prompt.submit', { taskId, text: 'hold-turn', mode: 'auto' });
    await waitUntil(() => (rt.db.prepare("SELECT COUNT(*) AS c FROM events WHERE type = 'turn_started'").get() as { c: number }).c >= 1, 8_000, 'turn started');

    const sr = await client.request<{ status: string }>('prompt.submit', { taskId, text: 'steer instruction alpha', mode: 'steer' });
    expect(sr.status).toBe('steered');

    await waitUntil(async () => {
      const r = await client.request<{ task: { status: string } }>('task.get', { taskId });
      return r.task.status === 'done';
    }, 10_000, 'task done after steer completes turn');

    const log = readFakeLog(logPath);
    expect(log.filter((e) => e.kind === 'prompt_received')).toHaveLength(1);
    expect(log.some((e) => e.kind === 'steer_received' && e.message === 'steer instruction alpha')).toBe(true);
  }, 30_000);

  it('mode=auto queues prompt during turn and flushes after settle without prematurely marking run done', async () => {
    const { repoDir } = makeMiniTsRepo();
    const logPath = path.join(makeTmp(), 'fake.jsonl');
    const fakeOmp = writeAutonomyFakeOmp(makeTmp());
    const rt = await startAutoDaemon(fakeOmp, logPath);
    const client = await connectClient(rt.socketPath);

    const { taskId } = await client.request<{ taskId: string }>('task.create', {
      spec: { title: 'queue task', objective: 'queue test', cwd: repoDir, metadata: { verifyOnSettle: false } },
    });
    await client.request('prompt.submit', { taskId, text: 'slow-turn' });
    await waitUntil(() => (rt.db.prepare("SELECT COUNT(*) AS c FROM events WHERE type = 'turn_started'").get() as { c: number }).c >= 1, 8_000, 'slow turn started');

    const qr = await client.request<{ status: string; queuedCount?: number }>('prompt.submit', { taskId, text: 'follow-up-beta' });
    expect(qr.status).toBe('queued');
    expect(qr.queuedCount).toBe(1);

    // Immediately after queuing task must NOT be marked done prematurely
    const mid = await client.request<{ task: { status: string } }>('task.get', { taskId });
    expect(mid.task.status).not.toBe('done');

    await waitUntil(() => {
      const prompts = readFakeLog(logPath).filter((e) => e.kind === 'prompt_received');
      return prompts.length === 2 && String(prompts[1]!.message).includes('follow-up-beta');
    }, 10_000, 'queued follow-up delivered as next prompt after first turn settle');

    await waitUntil(async () => {
      const r = await client.request<{ task: { status: string } }>('task.get', { taskId });
      return r.task.status === 'done';
    }, 15_000, 'task done only after follow-up turn completes');

    const prompts = readFakeLog(logPath).filter((e) => e.kind === 'prompt_received');
    expect(String(prompts[0]!.message)).toBe('slow-turn');
    expect(String(prompts[1]!.message)).toContain('follow-up-beta');
    const types = (rt.db.prepare("SELECT DISTINCT type FROM events").all() as Array<{ type: string }>).map((r) => r.type);
    expect(types).toContain('prompt_queued');
  }, 30_000);

  it('mode=interrupt aborts current turn without finalizing it and runs the new prompt cleanly to done', async () => {
    const { repoDir } = makeMiniTsRepo();
    const logPath = path.join(makeTmp(), 'fake.jsonl');
    const fakeOmp = writeAutonomyFakeOmp(makeTmp());
    const rt = await startAutoDaemon(fakeOmp, logPath);
    const client = await connectClient(rt.socketPath);

    const { taskId } = await client.request<{ taskId: string }>('task.create', {
      spec: { title: 'interrupt task', objective: 'interrupt test', cwd: repoDir, metadata: { verifyOnSettle: false } },
    });
    await client.request('prompt.submit', { taskId, text: 'hold-turn' });
    await waitUntil(() => (rt.db.prepare("SELECT COUNT(*) AS c FROM events WHERE type = 'turn_started'").get() as { c: number }).c >= 1, 8_000, 'hold turn started');

    const res = await client.request<{ status: string; runId: string }>('prompt.submit', { taskId, text: 'after-interrupt fresh instruction', mode: 'interrupt' });
    expect(res.status).toBe('accepted');

    await waitUntil(async () => {
      const r = await client.request<{ task: { status: string } }>('task.get', { taskId });
      return r.task.status === 'done';
    }, 15_000, 'task done after post-interrupt turn');

    const log = readFakeLog(logPath);
    const abortIdx = log.findIndex((e) => e.kind === 'abort_received');
    const prompts = log.filter((e) => e.kind === 'prompt_received');
    expect(abortIdx).toBeGreaterThan(0);
    expect(prompts).toHaveLength(2);
    expect(prompts[1]!.seq).toBeGreaterThan(log[abortIdx]!.seq);
    expect(String(prompts[1]!.message)).toContain('after-interrupt fresh instruction');

    const wtPath = String((await client.request<{ recentRuns: Array<Record<string, unknown>> }>('task.get', { taskId })).recentRuns[0]!.worktreePath);
    expect(fs.readFileSync(path.join(wtPath, 'src', 'last-prompt.txt'), 'utf8').trim()).toBe('after-interrupt fresh instruction');
  }, 30_000);
});

describe('checkpoint rollback helper isolation safety', () => {
  it('restores isolated worktree tree to target checkpoint hash and refuses non-isolated main checkout paths', async () => {
    const { repoDir } = makeMiniTsRepo();
    // Use startDaemon's db for createWorktree so worktrees table exists & in sync
    const fakeOmp = writeAutonomyFakeOmp(makeTmp());
    const rt = await startAutoDaemon(fakeOmp, path.join(makeTmp(), 'l.jsonl'));
    const cfgObj = rt.config;

    const wt = await createWorktree({
      repoRoot: repoDir,
      taskId: 'task_rb_test',
      branchSlug: 'rb',
      baseRef: 'HEAD',
      runnerId: cfgObj.runnerId,
      stateDir: cfgObj.worktreeStateDir,
      db: rt.db,
    });
    const wsInfo = {
      worktreePath: wt.rootPath,
      worktreeId: wt.worktreeId,
      repoRoot: repoDir,
      baseSha: wt.baseSha,
      isolated: true,
    };

    // Checkpoint state A (original calc.js)
    const ckptA = await createCheckpoint({ db: rt.db, worktreeId: wt.worktreeId, taskId: 'task_rb_test' });

    // Modify and checkpoint state B
    fs.writeFileSync(path.join(wt.rootPath, 'src', 'calc.js'), 'export function add(a,b){ return 999; }\n');
    const ckptB = await createCheckpoint({ db: rt.db, worktreeId: wt.worktreeId, taskId: 'task_rb_test' });
    expect(ckptB.treeHash).not.toBe(ckptA.treeHash);

    const res = await rollbackIsolatedWorktreeToCommit(cfgObj, wsInfo, ckptA.commitOid);
    expect(res.ok).toBe(true);
    expect(res.treeHash).toBe(ckptA.treeHash);
    expect(await computeTreeHash(wt.rootPath)).toBe(ckptA.treeHash);
    // Main checkout untouched
    expect(fs.readFileSync(path.join(repoDir, 'src', 'calc.js'), 'utf8')).toContain('return a - b;');

    await expect(
      rollbackIsolatedWorktreeToCommit(cfgObj, { worktreePath: repoDir, repoRoot: repoDir, isolated: false }, ckptA.commitOid),
    ).rejects.toMatchObject({ code: 'POLICY_DENIED', reasonCode: 'rollback_path_not_isolated' });
  }, 30_000);
});
