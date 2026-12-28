import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

export interface FakeExeStep {
  delayMs?: number;
  stdout?: string;
  ndjson?: unknown[];
  stderr?: string;
  exitCode?: number;
  /** Only consume this step when at least one CLI arg equals or contains matchArg (when omitted, matches all). */
  matchArg?: string;
}

export type FakeExeScript = FakeExeStep[] | { steps: FakeExeStep[]; repeatLast?: boolean };

export interface MakeFakeExeOptions {
  dir?: string;
  name?: string;
  behaviorScript: FakeExeScript;
}

export interface FakeInvocation {
  pid: number;
  argv: string[];
  stdin: string;
  ts: number;
  stepIndex: number;
}

export interface FakeExecutableHandle {
  path: string;
  exePath: string;
  dir: string;
  logPath: string;
  behaviorPath: string;
  readInvocations(): FakeInvocation[];
}

/**
 * Generates a self-contained Node shebang executable that:
 * - records argv + full stdin as NDJSON lines to a sidecar log file (synchronous append before exit),
 * - consumes behavior steps per matching invocation (persisted step cursor on disk so separate processes advance),
 * - supports output NDJSON objects, raw stdout/stderr strings, exact ms delay (Atomics.wait, no busy-spin) and exit codes.
 */
export function makeFakeExecutable(options: MakeFakeExeOptions): FakeExecutableHandle {
  const name = options.name ?? 'fake-cli';
  if (!/^[A-Za-z0-9._-]+$/.test(name)) throw new Error(`Invalid fake executable name: ${name}`);
  const rawDir = options.dir ? path.resolve(options.dir) : fs.mkdtempSync(path.join(os.tmpdir(), 'wb-fake-exe-'));
  fs.mkdirSync(rawDir, { recursive: true });
  const dir = fs.realpathSync(rawDir);

  const exePath = path.join(dir, name);
  const logPath = path.join(dir, `${name}.invocations.jsonl`);
  const behaviorPath = path.join(dir, `${name}.behavior.json`);
  const counterPath = path.join(dir, `${name}.step-cursor`);

  const normalized = Array.isArray(options.behaviorScript)
    ? { steps: options.behaviorScript, repeatLast: true }
    : { repeatLast: true, ...options.behaviorScript };
  if (normalized.steps.length === 0) {
    normalized.steps = [{ exitCode: 0 }];
  }

  fs.writeFileSync(behaviorPath, JSON.stringify(normalized), { mode: 0o600 });

  const script = `#!/usr/bin/env node
'use strict';
const fs = require('node:fs');
const behaviorPath = ${JSON.stringify(behaviorPath)};
const logPath = ${JSON.stringify(logPath)};
const counterPath = ${JSON.stringify(counterPath)};

const cfg = JSON.parse(fs.readFileSync(behaviorPath, 'utf8'));
const chunks = [];
let stdinDone = false;

function sleepSync(ms) {
  if (ms > 0) Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);
}

function run() {
  if (stdinDone) return;
  stdinDone = true;
  const stdinText = Buffer.concat(chunks).toString('utf8');
  const argv = process.argv.slice(2);

  let cursor = 0;
  try { cursor = parseInt(fs.readFileSync(counterPath, 'utf8').trim(), 10) || 0; } catch {}
  const steps = cfg.steps || [{ exitCode: 0 }];
  let chosenIdx = cursor;
  let step = steps[Math.min(cursor, steps.length - 1)];
  for (let i = cursor; i < steps.length; i++) {
    if (!steps[i].matchArg || argv.some((a) => a === steps[i].matchArg || a.includes(steps[i].matchArg))) {
      chosenIdx = i;
      step = steps[i];
      break;
    }
  }
  fs.writeFileSync(counterPath, String(chosenIdx + 1));

  fs.appendFileSync(logPath, JSON.stringify({ pid: process.pid, argv, stdin: stdinText, ts: Date.now(), stepIndex: chosenIdx }) + '\\n');

  sleepSync(Number(step.delayMs || 0));
  if (step.stderr) fs.writeSync(2, String(step.stderr));
  if (Array.isArray(step.ndjson)) {
    for (const item of step.ndjson) fs.writeSync(1, JSON.stringify(item) + '\\n');
  }
  if (step.stdout) fs.writeSync(1, String(step.stdout));
  process.exit(typeof step.exitCode === 'number' ? step.exitCode : 0);
}

process.stdin.on('data', (d) => chunks.push(Buffer.from(d)));
process.stdin.on('end', run);
process.stdin.on('error', run);
if (process.stdin.isTTY) {
  setTimeout(run, 10);
} else {
  process.stdin.resume();
}
`;

  fs.writeFileSync(exePath, script, { mode: 0o755 });
  fs.chmodSync(exePath, 0o755);

  return {
    path: exePath,
    exePath,
    dir,
    logPath,
    behaviorPath,
    readInvocations() {
      if (!fs.existsSync(logPath)) return [];
      return fs.readFileSync(logPath, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l) as FakeInvocation);
    },
  };
}
