#!/usr/bin/env node
// Fake `glab` binary for offline forge-gitlab tests. Never touches network or user config.
// Env:
//   FAKE_GLAB_LOG              JSONL file appended with one entry per invocation
//   FAKE_GLAB_SCENARIO_FILE    JSON file { steps: [...], repeatLast?: boolean, rules?: [...] }
// Each step supports:
//   statusCode, exitCode, retryAfter (string|number), stderr, stdout, json, ndjson (array),
//   hangMs (keep running after reading stdin & logging), delayBeforeRespondMs, partialStdout.
import fs from 'node:fs';
import path from 'node:path';

const argv = process.argv.slice(2);
if (argv.includes('--version')) {
  process.stdout.write('glab 1.136.0 (fake)\n');
  process.exit(0);
}

const logPath = process.env.FAKE_GLAB_LOG;
const scenarioPath = process.env.FAKE_GLAB_SCENARIO_FILE;

function readAllStdin() {
  return new Promise((resolve) => {
    const chunks = [];
    process.stdin.on('data', (c) => chunks.push(c));
    process.stdin.on('end', () => resolve(Buffer.concat(chunks).toString('utf8')));
    process.stdin.on('error', () => resolve(Buffer.concat(chunks).toString('utf8')));
    process.stdin.resume();
    setTimeout(() => resolve(Buffer.concat(chunks).toString('utf8')), 2_000).unref();
  });
}

const stdin = await readAllStdin();
const startedAt = Date.now();
let seq = 0;

if (logPath) {
  try {
    if (fs.existsSync(logPath)) {
      const lines = fs.readFileSync(logPath, 'utf8').split('\n').filter((l) => l.includes('"kind":"start"'));
      seq = lines.length;
    }
  } catch { /* first write */ }
}

let cfg = { steps: [] };
try {
  if (scenarioPath && fs.existsSync(scenarioPath)) cfg = JSON.parse(fs.readFileSync(scenarioPath, 'utf8'));
} catch { /* fallback */ }

const steps = Array.isArray(cfg.steps) ? cfg.steps : [];
let step = steps[seq];
if (!step) {
  if (steps.length > 0 && cfg.repeatLast !== false) step = steps[steps.length - 1];
  else step = { exitCode: 0, json: {} };
}

// Optional rules matched in order (override selected step fields).
if (Array.isArray(cfg.rules)) {
  const methodIdx = argv.indexOf('--method');
  const method = methodIdx >= 0 ? String(argv[methodIdx + 1]).toUpperCase() : 'GET';
  const nonFlagEndpoint = argv.find((a, i) => i >= 2 && !a.startsWith('-') && (i === 0 || !['--method', '--input', '--form', '--raw-field', '--hostname'].includes(argv[i - 1])));
  for (const rule of cfg.rules) {
    const when = rule.when ?? {};
    if (when.method && String(when.method).toUpperCase() !== method) continue;
    if (when.endpointIncludes && !String(nonFlagEndpoint ?? '').includes(when.endpointIncludes)) continue;
    if (when.seq !== undefined && when.seq !== seq + 1) continue;
    step = { ...step, ...rule.respond, statusCode: rule.respond?.statusCode ?? step.statusCode };
  }
}

function appendEndLine() {
  if (!logPath) return;
  try {
    fs.appendFileSync(logPath, JSON.stringify({ kind: 'end', seq: seq + 1, pid: process.pid, at: Date.now() }) + '\n');
  } catch { /* ignore */ }
}

process.on('exit', appendEndLine);

if (logPath) {
  fs.mkdirSync(path.dirname(logPath), { recursive: true });
  const entry = {
    kind: 'start',
    seq: seq + 1,
    pid: process.pid,
    at: startedAt,
    argv,
    stdin,
    env: {
      GIT_TERMINAL_PROMPT: process.env.GIT_TERMINAL_PROMPT ?? null,
      GLAB_CHECK_UPDATE: process.env.GLAB_CHECK_UPDATE ?? null,
      NO_COLOR: process.env.NO_COLOR ?? null,
      GLAB_DEBUG_HTTP: process.env.GLAB_DEBUG_HTTP ?? null,
    },
  };
  fs.appendFileSync(logPath, JSON.stringify(entry) + '\n');
}

function writeStdoutPayload(s, thenExit) {
  let text = '';
  if (typeof s.stdout === 'string') text += s.stdout;
  if (s.json !== undefined) text += JSON.stringify(s.json);
  if (Array.isArray(s.ndjson)) {
    if (text.length > 0 && !text.endsWith('\n')) text += '\n';
    text += s.ndjson.map((x) => JSON.stringify(x)).join('\n') + '\n';
  }
  if (s.partialStdout) text += s.partialStdout;
  if (text.length > 0) process.stdout.write(text);
  thenExit();
}

const emitResponse = () => {
  const status = step.statusCode;
  const isErrorStatus = typeof status === 'number' && status >= 400;
  const exitCode = step.exitCode !== undefined ? step.exitCode : isErrorStatus ? 1 : 0;

  if (isErrorStatus || typeof step.stderr === 'string') {
    let errText = '';
    if (isErrorStatus) {
      errText += `glab: HTTP ${status}\n`;
      if (step.retryAfter !== undefined) errText += `Retry-After: ${String(step.retryAfter)}\n`;
    }
    if (typeof step.stderr === 'string') errText += step.stderr;
    if (errText) process.stderr.write(errText);
  }

  writeStdoutPayload(step, () => process.exit(exitCode));
};

if (typeof step.delayBeforeRespondMs === 'number' && step.delayBeforeRespondMs > 0) {
  setTimeout(() => {
    if (typeof step.hangMs === 'number' && step.hangMs > 0) {
      setTimeout(() => process.exit(typeof step.exitAfterHang === 'number' ? step.exitAfterHang : 0), step.hangMs);
    } else {
      emitResponse();
    }
  }, step.delayBeforeRespondMs);
} else if (typeof step.hangMs === 'number' && step.hangMs > 0) {
  if (step.partialStdout) process.stdout.write(String(step.partialStdout));
  setTimeout(() => process.exit(typeof step.exitAfterHang === 'number' ? step.exitAfterHang : 0), step.hangMs);
} else {
  emitResponse();
}
