#!/usr/bin/env node
// Scripted fake omp RPC agent for M1 E2E (zero paid model, deterministic).
// Supports: ready/negotiate_protocol/get_state/prompt/steer/abort/get_messages_page, persistent native store,
// crash-before-ack one-shot arming, and `omp session lease --json -- <ids>` CLI lease probing.
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import readline from 'node:readline';
import { spawnSync } from 'node:child_process';

const argv = process.argv.slice(2);

if (argv.includes('--version')) {
  process.stdout.write('omp/19.8.15\n');
  process.exit(0);
}

if (argv[0] === 'session' && argv[1] === 'lease') {
  const dashIdx = argv.indexOf('--');
  const ids = dashIdx >= 0 ? argv.slice(dashIdx + 1) : argv.slice(2).filter((a) => !a.startsWith('-') && a !== 'json');
  const leaseFile = process.env.WB_FAKE_LEASE_FILE || '';
  let heldAll = [];
  if (leaseFile && fs.existsSync(leaseFile)) {
    try {
      const parsed = JSON.parse(fs.readFileSync(leaseFile, 'utf8'));
      if (Array.isArray(parsed.held)) heldAll = parsed.held;
    } catch {}
  }
  const held = ids.filter((id) => heldAll.includes(id));
  const callLog = process.env.WB_FAKE_LEASE_CALL_LOG || '';
  if (callLog) {
    try { fs.appendFileSync(callLog, JSON.stringify({ ids, held, at: Date.now(), pid: process.pid }) + '\n'); } catch {}
  }
  process.stdout.write(JSON.stringify({ held, unknown: [] }) + '\n');
  process.exit(0);
}

const getIdx = (flag) => {
  const i = argv.indexOf(flag);
  return i >= 0 ? argv[i + 1] : undefined;
};

const storeDir = process.env.WB_FAKE_OMP_STORE_DIR || path.join(process.env.TMPDIR || '/tmp', 'fake-omp-store');
fs.mkdirSync(storeDir, { recursive: true });

const explicitSessionId = getIdx('--session-id');
const resumeArg = getIdx('--resume');
const sessionId = explicitSessionId
  ? String(explicitSessionId).toLowerCase()
  : resumeArg
    ? (resumeArg.endsWith('.jsonl') ? path.basename(resumeArg, '.jsonl') : resumeArg).toLowerCase()
    : crypto.randomUUID().toLowerCase();

const storePath = path.join(storeDir, `session-${sessionId}.json`);
function loadStore() {
  if (fs.existsSync(storePath)) {
    try {
      const d = JSON.parse(fs.readFileSync(storePath, 'utf8'));
      if (Array.isArray(d.messages)) return d;
    } catch {}
  }
  return { sessionId, messages: [], nextSeq: 0 };
}
let store = loadStore();
function saveStore() {
  const tmp = `${storePath}.${process.pid}.tmp`;
  fs.writeFileSync(tmp, JSON.stringify(store, null, 2));
  fs.renameSync(tmp, storePath);
}
saveStore();

const promptLogFile = process.env.WB_FAKE_AGENT_PROMPT_LOG || '';
const crashArmFile = process.env.WB_FAKE_CRASH_ARM_FILE || '';

function logPrompt(entry) {
  if (!promptLogFile) return;
  try { fs.appendFileSync(promptLogFile, JSON.stringify({ agent: 'omp', sessionId, pid: process.pid, ts: Date.now(), ...entry }) + '\n'); } catch {}
}

function logSide(entry) {
  const f = process.env.WB_FAKE_OMP_SIDE_LOG || '';
  if (!f) return;
  try { fs.appendFileSync(f, JSON.stringify({ sessionId, pid: process.pid, ts: Date.now(), ...entry }) + '\n'); } catch {}
}

function writeStdout(obj) {
  try { fs.writeSync(1, JSON.stringify(obj) + '\n', 'utf8'); } catch {}
}

let streaming = false;

function completeTurn(promptId, text, status = 'completed') {
  streaming = false;
  const idx = store.messages.length;
  store.messages.push({ role: 'assistant', content: text, text, seq: ++store.nextSeq });
  void idx;
  try { saveStore(); } catch {}
  writeStdout({
    type: 'message_end',
    message: { role: 'assistant', content: [{ type: 'text', text }], stopReason: 'stop' },
    messageId: `m_${String(promptId)}`,
  });
  writeStdout({ type: 'agent_end', messages: [], isTerminal: true, yielded: true });
  writeStdout({ type: 'prompt_result', id: promptId, agentInvoked: true, status, sessionSettled: true });
  writeStdout({ type: 'session_settled', reason: status });
}

writeStdout({
  type: 'ready',
  protocolVersion: 1,
  supportedProtocolVersions: [1, 2],
  maxFrameBytes: 1048576,
  maxReassembledFrameBytes: 67108864,
});

function runDirectiveActions(msg, cwd) {
  if (msg.includes('[[OMP_LEAVE_FAILING]]')) {
    // Omp leg makes partial progress: add a failing acceptance test file and run node --test to capture real failure output.
    try {
      fs.writeFileSync(
        path.join(cwd, 'test', 'handoff.test.js'),
        "import test from 'node:test';\nimport assert from 'node:assert/strict';\nimport { add } from '../src/calc.js';\ntest('handoff acceptance add works', () => { assert.equal(add(2, 3), 5); });\n",
      );
    } catch {}
    const t = spawnSync(process.execPath, ['--test'], { cwd, encoding: 'utf8', timeout: 15_000 });
    const failedOut = ((t.stderr || '') + (t.stdout || '')).slice(0, 400);
    return `OMP leg finished plan and left failing test (exit=${t.status}). Failure signature excerpt: ${failedOut.replace(/\s+/g, ' ').slice(0, 180)}`;
  }
  if (msg.includes('[[OMP_FINAL_FIX]]')) {
    try {
      fs.writeFileSync(
        path.join(cwd, 'src', 'calc.js'),
        "/**\n * @param {number} a\n * @param {number} b\n * @returns {number}\n */\nexport function add(a, b) {\n  return a + b;\n}\n\nexport function sub(a, b) {\n  return a - b;\n}\n",
      );
    } catch {}
    const t = spawnSync(process.execPath, ['--test'], { cwd, encoding: 'utf8', timeout: 15_000 });
    return `OMP final fix applied and tests executed exit=${t.status}: ${t.status === 0 ? 'ALL TESTS GREEN' : 'TESTS STILL FAILING'}`;
  }
  return `omp fake reply: ${msg.slice(0, 120)}`;
}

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
        model: { id: 'demo-m1', provider: 'fake' },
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
  if (f.type === 'get_messages_page') {
    logSide({ kind: 'get_messages_page', count: store.messages.length });
    writeStdout({
      type: 'response',
      id: f.id,
      command: 'get_messages_page',
      success: true,
      data: {
        messages: store.messages.map((m, i) => ({ role: m.role, content: m.content, text: typeof m.text === 'string' ? m.text : (typeof m.content === 'string' ? m.content : ''), seq: m.seq ?? i + 1 })),
        hasMore: false,
        nextCursor: null,
      },
    });
    return;
  }
  if (f.type === 'steer') {
    writeStdout({ type: 'response', id: f.id, command: 'steer', success: true });
    return;
  }
  if (f.type === 'abort') {
    writeStdout({ type: 'response', id: f.id, command: 'abort', success: true });
    completeTurn(f.id, 'aborted', 'aborted');
    return;
  }
  if (f.type === 'prompt') {
    const msg = String(f.message || '');
    store.messages.push({ role: 'user', content: msg, text: msg, seq: ++store.nextSeq });
    saveStore();
    logPrompt({ text: msg, marker: (msg.match(/wb-delivery:[A-Za-z0-9_-]+/) || [null])[0] });

    if (crashArmFile && fs.existsSync(crashArmFile)) {
      try {
        const arm = JSON.parse(fs.readFileSync(crashArmFile, 'utf8'));
        if (arm && arm.kind === 'prompt' && msg.includes(String(arm.match))) {
          fs.unlinkSync(crashArmFile);
          logPrompt({ text: msg, crashWithheld: true, marker: (msg.match(/wb-delivery:[A-Za-z0-9_-]+/) || [null])[0] });
          if (arm.readyFile) fs.writeFileSync(arm.readyFile, JSON.stringify({ sessionId, pid: process.pid, deliveryMarker: (msg.match(/wb-delivery:[A-Za-z0-9_-]+/) || [null])[0], at: Date.now() }));
          logSide({ kind: 'crash_withheld_ack', deliveryMarker: (msg.match(/wb-delivery:[A-Za-z0-9_-]+/) || [null])[0] });
          // Persist prompt already done above; deliberately send NO response and NO completion frames.
          return;
        }
      } catch {}
    }

    streaming = true;
    writeStdout({ type: 'response', id: f.id, command: 'prompt', success: true });
    writeStdout({ type: 'agent_start' });
    const reply = runDirectiveActions(msg, f.cwd || getIdx('--cwd') || process.cwd());
    setTimeout(() => completeTurn(f.id, reply), 10);
    return;
  }
  writeStdout({ type: 'response', id: f.id, command: String(f.type), success: true, data: {} });
});

process.stdin.on('end', () => process.exit(0));
process.stdin.on('close', () => process.exit(0));
process.on('SIGTERM', () => process.exit(0));
process.on('SIGINT', () => process.exit(0));
