import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { afterEach, describe, expect, it } from 'vitest';
import { RpcRemoteError, UdsClient } from '@wb/protocol/uds-client';
import { actionDigestOf } from '../src/autonomy/supervisor.js';
import { closeAllHostLockConnections } from '@wb/workspace/pool/host-lock';
import { startDaemon, type DaemonRuntime } from '../src/composition.js';

const tmpDirs: string[] = [];
const runtimes: DaemonRuntime[] = [];
const clients: UdsClient[] = [];

afterEach(async () => {
  while (clients.length) { try { await clients.pop()!.close(); } catch {} }
  while (runtimes.length) { try { await runtimes.pop()!.stop({ graceMs: 4_000 }); } catch {} }
  closeAllHostLockConnections();
  while (tmpDirs.length) { try { fs.rmSync(tmpDirs.pop()!, { recursive: true, force: true, maxRetries: 3, retryDelay: 50 }); } catch {} }
});

function makeTmp(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-p0-'));
  tmpDirs.push(d);
  return d;
}

async function waitUntil(pred: () => boolean | Promise<boolean>, timeoutMs = 25_000, label = 'condition'): Promise<void> {
  const t0 = Date.now();
  for (;;) {
    if (await pred()) return;
    if (Date.now() - t0 > timeoutMs) throw new Error(`waitUntil timeout: ${label}`);
    await new Promise((r) => setTimeout(r, 50));
  }
}

function makeMiniTsRepo(): string {
  const base = makeTmp();
  const repoDir = path.join(base, 'mini-ts');
  fs.mkdirSync(path.join(repoDir, 'src'), { recursive: true });
  fs.mkdirSync(path.join(repoDir, 'test'), { recursive: true });
  fs.writeFileSync(path.join(repoDir, 'package.json'), JSON.stringify({ name: 'mini-ts', private: true, type: 'module', scripts: { test: 'node --test' } }));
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
  return repoDir;
}

function writeFakeOmp(dir: string): string {
  fs.mkdirSync(dir, { recursive: true });
  const bin = path.join(dir, 'fake-omp-p0');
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

    if (promptCounter === 1 && msg.includes('claim-done')) {
      completeTurn(f.id, 'Done! All tests pass (false agent self-report).');
      return;
    }
    if (promptCounter >= 2) {
      try {
        fs.writeFileSync(path.join(process.cwd(), 'src', 'calc.js'), 'export function add(a, b) { return a + b; }\\nexport function sub(a, b) { return a - b; }\\n');
      } catch {}
      completeTurn(f.id, 'Applied real fix to calc.add during repair');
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

async function bootDaemon(): Promise<{ rt: DaemonRuntime; client: UdsClient; logPath: string }> {
  const home = makeTmp();
  const logPath = path.join(makeTmp(), 'fake.jsonl');
  const fakeOmp = writeFakeOmp(makeTmp());
  const rt = await startDaemon({
    workbenchHome: home,
    socketPath: path.join(home, 'd.sock'),
    ompBinaryPath: fakeOmp,
    ompEnv: { AUTO_FAKE_LOG: logPath },
    gateTimeoutMs: 10_000,
  });
  runtimes.push(rt);
  const client = new UdsClient({ socketPath: rt.socketPath, requestTimeoutMs: 15_000 });
  clients.push(client);
  await client.connect(5_000);
  return { rt, client, logPath };
}

describe('Phase 0 Super-agent mission read model and autonomy launch closure', () => {
  it('default workbench.launch (no mode) enters AutonomySupervisor: blocks false self-report, records rejected hypothesis, self-repairs to verified done', async () => {
    const { client, logPath } = await bootDaemon();
    const repoDir = makeMiniTsRepo();
    const contract = {
      schemaVersion: 1 as const,
      version: 1,
      criteria: [
        { id: 'node-tests', kind: 'test' as const, text: 'Core runs node --test independently', required: true, params: { argv: [process.execPath, '--test'] } },
      ],
      protectedPaths: ['test/calc.test.js'],
    };

    const launched = await client.request<{ taskId: string; mode: string; runId?: string; status: string }>('workbench.launch', {
      goal: 'claim-done-without-fixing',
      cwd: repoDir,
      acceptanceContract: contract,
      idempotencyKey: 'p0-autonomy-e2e-1',
    });
    expect(launched.mode).toBe('autonomy');
    expect(launched.taskId).toBeTruthy();
    expect(launched.runId).toBeTruthy();

    const dup = await client.request<{ taskId: string; reused: boolean }>('workbench.launch', {
      goal: 'claim-done-without-fixing',
      cwd: repoDir,
      acceptanceContract: contract,
      idempotencyKey: 'p0-autonomy-e2e-1',
    });
    expect(dup.taskId).toBe(launched.taskId);
    expect(dup.reused).toBe(true);

    let lastMission: Record<string, unknown> | null = null;
    try {
      await waitUntil(async () => {
        lastMission = await client.request<Record<string, unknown>>('workbench.mission', { taskId: launched.taskId });
        const task = lastMission.task as { status: string };
        return task.status === 'done' || task.status === 'failed';
      }, 18_000, 'supervised mission reaches verified done');
    } catch (err) {
      let logSummary = '';
      try {
        logSummary = fs.readFileSync(logPath, 'utf8').split('\n').filter(Boolean).map((l) => {
          const j = JSON.parse(l) as Record<string, unknown>;
          return `${String(j.kind)}#${String(j.promptIndex ?? '')}:${String(j.message ?? '').slice(0, 120).replace(/\s+/g, ' ')}`;
        }).join('\n');
      } catch {}
      const runsSummary = lastMission ? JSON.stringify((lastMission.recentRuns as unknown[]) ?? []).slice(0, 1200) : '';
      throw new Error(`${String((err as Error).message)}\nTASK=${JSON.stringify(lastMission?.task)}\nVERIFS=${JSON.stringify(lastMission?.verifications).slice(0, 1500)}\nLOGS:\n${logSummary}\nRUNS=${runsSummary}`);
    }

    const mission = lastMission!;
    const task = mission.task as { status: string };
    expect(task.status).toBe('done');
    const hypotheses = mission.hypotheses as Array<{ status: string; statement?: string }>;
    expect(hypotheses.some((h) => h.status === 'rejected')).toBe(true);
    const recentRuns = mission.recentRuns as Array<Record<string, unknown>>;
    const ver = recentRuns[0]!.verification as Record<string, unknown>;
    expect(ver).toBeTruthy();
    expect(ver.status).toBe('passed');
    expect(mission.steerQueue).toMatchObject({ queuedCount: 0, turnInFlight: false });
    expect(typeof (mission.steerQueue as { turnInFlight: boolean }).turnInFlight).toBe('boolean');

    const overview = await client.request<Record<string, unknown>>('workbench.overview', { limit: 50 });
    expect(overview).toHaveProperty('attention');
    expect(overview).toHaveProperty('supervisor');
    const missions = overview.missions as Array<{ taskId: string; status: string; mode: string }>;
    const m0 = missions.find((x) => x.taskId === launched.taskId)!;
    expect(m0.status).toBe('done');
    expect(m0.mode).toBe('autonomy');
  }, 45_000);

  it('exposes kernel actionDigest on overview/mission, blocks wrong digest, resolves with correct digest, and serves resources', async () => {
    const { rt, client } = await bootDaemon();
    const launched = await client.request<{ taskId: string; status: string }>('workbench.launch', {
      goal: 'digest probe task',
      mode: 'autonomy',
      autoStart: false,
      idempotencyKey: 'p0-digest-probe-1',
    });
    expect(launched.status).toBe('ready');
    const taskId = launched.taskId;

    const digest = actionDigestOf({ command: 'pnpm test', cwd: '/proj-a', treeHash: 'deadbeef' });
    const gateId = 'gate_p0_digest_model';
    rt.runService.persistStandaloneDomainEvent('gate_opened', {
      gateId, title: '仅批准特定命令快照', revision: 1, choices: ['Approve', 'Deny'], taskId, actionDigest: digest,
    }, { taskId });

    const overview = await client.request<{ attention: { items: Array<Record<string, unknown>> } }>('workbench.overview', { limit: 20 });
    const att = overview.attention.items.find((i) => i.gateId === gateId);
    expect(att).toBeTruthy();
    expect(att!.actionDigest).toBe(digest);

    const mission = await client.request<{ openGates: Array<Record<string, unknown>>; steerQueue: Record<string, unknown>; plan: unknown }>('workbench.mission', { taskId });
    const mg = mission.openGates.find((g) => (g.id ?? g.gateId) === gateId);
    expect(mg).toBeTruthy();
    expect(mg!.actionDigest).toBe(digest);
    expect(mission.steerQueue).toHaveProperty('queuedCount');
    expect(mission.steerQueue).toHaveProperty('turnInFlight');

    try {
      await client.request('gate.resolve', { gateId, choice: 'Approve', actionDigest: actionDigestOf({ wrong: true }) });
      throw new Error('expected digest mismatch rejection');
    } catch (err) {
      expect(err).toBeInstanceOf(RpcRemoteError);
    }
    const missionStillOpen = await client.request<{ openGates: Array<Record<string, unknown>> }>('workbench.mission', { taskId });
    expect(missionStillOpen.openGates.some((g) => (g.id ?? g.gateId) === gateId)).toBe(true);

    await client.request('gate.resolve', { gateId, choice: 'Approve', actionDigest: digest });
    const missionAfter = await client.request<{ openGates: Array<Record<string, unknown>> }>('workbench.mission', { taskId });
    expect(missionAfter.openGates.some((g) => (g.id ?? g.gateId) === gateId)).toBe(false);

    const resources = await client.request<{ poolSlots: unknown[]; devices: unknown[] }>('workbench.resources', {});
    expect(Array.isArray(resources.poolSlots)).toBe(true);
    expect(Array.isArray(resources.devices)).toBe(true);
  }, 30_000);
});
