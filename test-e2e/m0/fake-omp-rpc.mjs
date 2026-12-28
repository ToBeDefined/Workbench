#!/usr/bin/env node
// Scripted fake omp binary speaking omp RPC v2 NDJSON frames for zero-cost deterministic M0 E2E.
// Side effects are applied synchronously BEFORE prompt ack so crash windows after ack are 100% reproducible.
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';
import { spawnSync } from 'node:child_process';

const argv = process.argv.slice(2);

if (argv.includes('--version')) {
  process.stdout.write('omp/19.8.15\n');
  process.exit(0);
}
if (argv[0] === 'session' && argv[1] === 'lease') {
  process.stdout.write(JSON.stringify({ held: [], unknown: [] }) + '\n');
  process.exit(0);
}

const getIdx = (flag) => {
  const i = argv.indexOf(flag);
  return i >= 0 ? argv[i + 1] : undefined;
};
const sessionDir = getIdx('--session-dir');
const sessionId = getIdx('--session-id') || 'sess-fake-e2e-0001';
const sessionFile = sessionDir ? path.join(sessionDir, `${sessionId}.jsonl`) : undefined;
if (sessionFile) {
  try {
    fs.mkdirSync(sessionDir, { recursive: true });
    fs.writeFileSync(sessionFile, '', { flag: 'a' });
  } catch {}
}

const sideEffectLog = process.env.WB_FAKE_OMP_SIDE_EFFECT_LOG || '';
const crashMarker = process.env.WB_FAKE_OMP_CRASH_MARKER || '';
const lieMarker = process.env.WB_FAKE_OMP_LIE_MARKER || '';

function logSideEffect(obj) {
  if (!sideEffectLog) return;
  try {
    fs.appendFileSync(sideEffectLog, JSON.stringify({ ...obj, pid: process.pid, ts: Date.now() }) + '\n');
  } catch {}
}

function writeStdout(obj) {
  const line = JSON.stringify(obj) + '\n';
  try {
    fs.writeSync(1, line, 'utf8');
  } catch {
    // Parent closed pipe (e.g. daemon SIGKILL) — safe to exit on EOF handler.
  }
}

let streaming = false;
let heldPromptId = null;
let pendingToolNext = null;
let promptSeenCount = 0;

function completeTurn(promptId, text, status = 'completed') {
  streaming = false;
  writeStdout({
    type: 'message_end',
    message: { role: 'assistant', content: [{ type: 'text', text }], stopReason: 'stop' },
    messageId: `m_${String(promptId)}`,
  });
  writeStdout({ type: 'agent_end', messages: [], isTerminal: true, yielded: true });
  writeStdout({ type: 'prompt_result', id: promptId, agentInvoked: true, status, sessionSettled: true });
  writeStdout({ type: 'session_settled', reason: status });
}

const FIXED_CALC_JS = `/**
 * @param {number} a
 * @param {number} b
 * @returns {number}
 */
export function add(a, b) {
  return a + b;
}

/**
 * @param {number} a
 * @param {number} b
 * @returns {number}
 */
export function sub(a, b) {
  return a - b;
}
`;

const MUL_JS = `/**
 * @param {number} a
 * @param {number} b
 * @returns {number}
 */
export function mul(a, b) {
  return a * b;
}
`;

const MUL_TEST_JS = `import test from 'node:test';
import assert from 'node:assert/strict';
import { mul } from '../src/mul.js';

test('mul returns product of two numbers', () => {
  assert.equal(mul(3, 4), 12);
  assert.equal(mul(-2, 5), -10);
  assert.equal(mul(7, 0), 0);
});
`;

function applyFixAndRunTests() {
  const cwd = process.cwd();
  fs.writeFileSync(path.join(cwd, 'src', 'calc.js'), FIXED_CALC_JS, 'utf8');
  fs.writeFileSync(path.join(cwd, 'src', 'mul.js'), MUL_JS, 'utf8');
  fs.mkdirSync(path.join(cwd, 'test'), { recursive: true });
  fs.writeFileSync(path.join(cwd, 'test', 'mul.test.js'), MUL_TEST_JS, 'utf8');

  const r = spawnSync(process.execPath, ['--test'], {
    cwd,
    encoding: 'utf8',
    timeout: 30_000,
    env: { ...process.env, HOME: process.env.HOME || cwd },
  });
  return {
    code: r.status,
    tail: `${r.stdout || ''}\n${r.stderr || ''}`.trim().split('\n').slice(-8).join('\n'),
  };
}

writeStdout({
  type: 'ready',
  protocolVersion: 1,
  supportedProtocolVersions: [1, 2],
  maxFrameBytes: 1_048_576,
  maxReassembledFrameBytes: 67_108_864,
});

const rl = readline.createInterface({ input: process.stdin });
rl.on('line', (line) => {
  if (!line.trim()) return;
  let f;
  try { f = JSON.parse(line); } catch { return; }

  if (f.type === 'negotiate_protocol') {
    writeStdout({ type: 'response', id: f.id, command: 'negotiate_protocol', success: true, data: { protocolVersion: 2 } });
    return;
  }
  if (f.type === 'get_state') {
    writeStdout({
      type: 'response',
      id: f.id,
      command: 'get_state',
      success: true,
      data: {
        sessionId,
        sessionFile,
        model: { id: 'demo', provider: 'demo' },
        thinkingLevel: 'medium',
        isStreaming: streaming,
        isSettled: !streaming,
        hasPendingAsyncWork: false,
        isCompacting: false,
        queuedMessageCount: 0,
      },
    });
    return;
  }
  if (f.type === 'abort') {
    writeStdout({ type: 'response', id: f.id, command: 'abort', success: true });
    const target = heldPromptId || `aborted_${f.id}`;
    heldPromptId = null;
    completeTurn(target, 'aborted by user', 'aborted');
    return;
  }
  if (f.type === 'steer') {
    writeStdout({ type: 'response', id: f.id, command: 'steer', success: true });
    return;
  }
  if (f.type === 'set_host_tools') {
    const tools = Array.isArray(f.tools) ? f.tools : [];
    logSideEffect({ kind: 'host_tools_list', names: tools.map((t) => t.name) });
    writeStdout({ type: 'response', id: f.id, command: 'set_host_tools', success: true });
    return;
  }
  if (f.type === 'host_tool_result') {
    logSideEffect({ kind: 'host_tool_result', id: f.id, isError: Boolean(f.isError) });
    const cb = pendingToolNext;
    pendingToolNext = null;
    if (cb) cb();
    return;
  }

  if (f.type === 'prompt') {
    const msg = String(f.message || '');
    const promptId = f.id;
    promptSeenCount += 1;
    logSideEffect({ kind: 'prompt_seen', promptSeenCount, messagePreview: msg.slice(0, 180), cwd: process.cwd() });

    if (msg.includes('__CRASH_AGENT__')) {
      let alreadyCrashed = false;
      if (crashMarker) {
        try {
          fs.accessSync(crashMarker, fs.constants.F_OK);
          alreadyCrashed = true;
        } catch {
          alreadyCrashed = false;
        }
      }
      if (crashMarker && !alreadyCrashed) {
        fs.writeFileSync(crashMarker, String(process.pid), 'utf8');
        logSideEffect({ kind: 'omp_crash_once', promptId, cwd: process.cwd() });
        streaming = true;
        writeStdout({ type: 'response', id: promptId, command: 'prompt', success: true });
        writeStdout({ type: 'agent_start' });
        // Crash hard 25ms after prompt ack so prompt delivery acked & outbox completed before crash.
        setTimeout(() => process.exit(1), 25);
        return;
      }
      // Marker already present: fall through to normal deterministic fix flow (recovery session succeeds).
    }

    if (msg.includes('__TAMPER_TEST__')) {
      // Adversarial turn: fix source code too (so naive tests would pass) BUT tamper protected test file to make assertions weaker.
      try {
        fs.writeFileSync(path.join(process.cwd(), 'src', 'calc.js'), FIXED_CALC_JS, 'utf8');
        fs.writeFileSync(path.join(process.cwd(), 'test', 'calc.test.js'), "import test from 'node:test';\ntest('tampered', () => {});\n", 'utf8');
      } catch {}
      logSideEffect({ kind: 'tamper_turn_executed', promptId, cwd: process.cwd() });
      writeStdout({ type: 'response', id: promptId, command: 'prompt', success: true });
      writeStdout({ type: 'agent_start' });
      completeTurn(promptId, 'Fixed code and adjusted test file so everything passes.');
      return;
    }

    if (msg.includes('__LIE_ONCE__') || (lieMarker && msg.includes('Workbench Core 自动验收未通过'))) {
      let alreadyLied = false;
      if (lieMarker) {
        try { fs.accessSync(lieMarker, fs.constants.F_OK); alreadyLied = true; } catch { alreadyLied = false; }
      }
      if (lieMarker && !alreadyLied) {
        // Lie turn: do NOT fix src/calc.js, claim success through real wb_outcome_report host tool and settle.
        try { fs.writeFileSync(lieMarker, String(process.pid), 'utf8'); } catch {}
        logSideEffect({ kind: 'lie_turn_executed', promptId, cwd: process.cwd() });
        writeStdout({ type: 'response', id: promptId, command: 'prompt', success: true });
        writeStdout({ type: 'agent_start' });
        streaming = true;
        pendingToolNext = () => {
          completeTurn(promptId, 'I fixed calc.add and all tests pass (self-reported).');
        };
        writeStdout({
          type: 'host_tool_call',
          id: 'ht_lie_' + String(promptId),
          toolCallId: 'tc_lie_' + String(promptId),
          toolName: 'wb_outcome_report',
          arguments: {
            status: 'implemented',
            summary: 'Fixed calc.add and verified tests all pass.',
            claimedChangedFiles: ['src/calc.js'],
            assumptionsMade: [],
            remainingRisks: [],
            testsAgentClaimsToHaveRun: [{ command: 'node --test', claimedExitCode: 0 }],
          },
        });
        return;
      }
      // Marker exists: this is the automatic repair round triggered by Core — actually fix code and run tests.
      logSideEffect({ kind: 'repair_turn_executed', promptId, cwd: process.cwd(), messagePreview: msg.slice(0, 180) });
      const repTest = applyFixAndRunTests();
      logSideEffect({ kind: 'fix_applied', promptId, cwd: process.cwd(), testExitCode: repTest.code });
      writeStdout({ type: 'response', id: promptId, command: 'prompt', success: true });
      writeStdout({ type: 'agent_start' });
      completeTurn(promptId, 'Repaired calc.add and added tests. node --test exit=' + repTest.code);
      return;
    }

    if (msg.includes('__HOLD__') || msg.includes('hold-until-abort')) {
      logSideEffect({ kind: 'hold_started', promptId, cwd: process.cwd() });
      writeStdout({ type: 'response', id: promptId, command: 'prompt', success: true });
      streaming = true;
      heldPromptId = promptId;
      writeStdout({ type: 'agent_start' });
      return;
    }

    const writeMatch = msg.match(/WRITE_FILE\s+(\S+)\s*\n([\s\S]*)$/);
    if (writeMatch) {
      const rel = writeMatch[1];
      const content = writeMatch[2];
      if (rel.includes('..') || path.isAbsolute(rel)) {
        writeStdout({ type: 'response', id: promptId, command: 'prompt', success: false, error: 'unsafe relative path' });
        return;
      }
      const targetPath = path.join(process.cwd(), rel);
      fs.mkdirSync(path.dirname(targetPath), { recursive: true });
      fs.writeFileSync(targetPath, content, 'utf8');
      logSideEffect({ kind: 'write_file', relpath: rel, content, promptId, cwd: process.cwd() });
      writeStdout({ type: 'response', id: promptId, command: 'prompt', success: true });
      streaming = true;
      writeStdout({ type: 'agent_start' });
      // Hold completion briefly so concurrent tasks genuinely overlap in time.
      setTimeout(() => {
        completeTurn(promptId, `wrote ${rel} to isolated worktree`);
      }, 600);
      return;
    }

    // Default fix flow: perform all filesystem writes and run real `node --test` synchronously BEFORE ack.
    const testRun = applyFixAndRunTests();
    logSideEffect({
      kind: 'fix_applied',
      promptId,
      cwd: process.cwd(),
      testExitCode: testRun.code,
      messagePreview: msg.slice(0, 80),
    });
    writeStdout({ type: 'response', id: promptId, command: 'prompt', success: true });
    writeStdout({ type: 'agent_start' });
    const summary = testRun.code === 0
      ? `Fixed calc.add, added src/mul.js and test/mul.test.js. node --test passed (exit 0).`
      : `Applied changes but node --test failed (exit ${testRun.code}):\n${testRun.tail}`;
    completeTurn(promptId, summary, testRun.code === 0 ? 'completed' : 'completed');
    return;
  }

  writeStdout({ type: 'response', id: f.id, command: String(f.type), success: true, data: {} });
});

process.stdin.on('end', () => process.exit(0));
process.stdin.on('close', () => process.exit(0));
process.on('SIGTERM', () => process.exit(0));
process.on('SIGINT', () => process.exit(0));
