#!/usr/bin/env node
// Manual REAL-MODEL cross-harness acceptance runner for M1 (NOT executed automatically in CI).
// Hard safety gates:
//   1. Refuses to run unless WB_RUN_LIVE_MODEL_TESTS=1 is explicitly set in env (exit code 2).
//   2. Enforces hard total budget <= $5 (per-session omp --max-cost and maxCostUsd budget, plus overall ceiling).
//   3. Never auto-spawns Tern windows or mutates user worktrees; uses a fresh temporary git repo per run.
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync, spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const HARD_MAX_USD = 5.0;

export function parseLiveArgs(argv) {
  let maxCostUsd = 1.0;
  let targetDriver = 'omp-rpc';
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === '--max-cost') maxCostUsd = Number(argv[++i]);
    else if (a.startsWith('--max-cost=')) maxCostUsd = Number(a.slice('--max-cost='.length));
    else if (a === '--target-driver') targetDriver = String(argv[++i]);
    else throw new Error(`unknown argument '${a}'`);
  }
  if (!Number.isFinite(maxCostUsd) || maxCostUsd <= 0 || maxCostUsd > HARD_MAX_USD) {
    throw new Error(`--max-cost must be in (0, ${HARD_MAX_USD}] USD; got ${maxCostUsd}`);
  }
  return { maxCostUsd, targetDriver };
}

function main() {
  if (process.env.WB_RUN_LIVE_MODEL_TESTS !== '1') {
    process.stderr.write(
      `[live-acceptance] REFUSED: live paid model acceptance is disabled by default. Set WB_RUN_LIVE_MODEL_TESTS=1 explicitly (hard budget cap $${HARD_MAX_USD}).\n`,
    );
    process.exit(2);
  }

  let parsed;
  try {
    parsed = parseLiveArgs(process.argv.slice(2));
  } catch (err) {
    process.stderr.write(`[live-acceptance] invalid args: ${err instanceof Error ? err.message : String(err)}\n`);
    process.exit(2);
  }

  const runRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-m1-live-'));
  const repoDir = path.join(runRoot, 'live-repo');
  fs.mkdirSync(repoDir, { recursive: true });
  fs.writeFileSync(path.join(repoDir, 'package.json'), '{"type":"module"}\n');
  fs.writeFileSync(path.join(repoDir, 'sum.js'), 'export function add(a, b) { return a - b; }\n');
  fs.writeFileSync(
    path.join(repoDir, 'sum.test.js'),
    "import test from 'node:test';\nimport assert from 'node:assert/strict';\nimport { add } from './sum.js';\ntest('add', () => assert.equal(add(2, 3), 5));\n",
  );
  execFileSync('git', ['init', '-q'], { cwd: repoDir });
  execFileSync('git', ['add', '.'], { cwd: repoDir });
  execFileSync('git', ['-c', 'user.name=WB Live', '-c', 'user.email=live@local', 'commit', '-qm', 'init'], { cwd: repoDir });

  // Delegate to the real-model Core entry with REAL omp binary (WB_LIVE_OMP_BINARY or omp on PATH), never fake agent.
  const ompBin = process.env.WB_LIVE_OMP_BINARY || 'omp';
  const coreEntry = path.join(HERE, 'live-core-entry.mjs');
  if (!fs.existsSync(coreEntry)) {
    process.stderr.write('[live-acceptance] live-core-entry.mjs missing; use live-driver guide in docs/qa/m1-acceptance.md\n');
    process.exit(3);
  }

  const env = {
    ...process.env,
    WORKBENCH_HOME: path.join(runRoot, 'wb-home'),
    WB_OMP_BINARY: ompBin,
    WB_OMP_MAX_COST_USD: String(parsed.maxCostUsd),
    WB_LIVE_REPO: repoDir,
    WB_LIVE_MAX_COST_USD: String(parsed.maxCostUsd),
    WB_LIVE_TARGET_DRIVER: parsed.targetDriver,
  };
  const ch = spawn(process.execPath, ['--conditions=source', '--import', import.meta.resolve('tsx'), coreEntry], {
    env,
    stdio: 'inherit',
  });
  ch.on('exit', (code) => process.exit(code ?? 1));
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
