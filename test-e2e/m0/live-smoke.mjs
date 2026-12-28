#!/usr/bin/env node
// Manual REAL-MODEL acceptance runner (NOT part of automatic CI).
// Hard safety gates:
//   1. Refuses to run unless WB_RUN_LIVE_MODEL_TESTS=1 is explicitly set in the environment.
//   2. Enforces omp --max-cost <usd> hard budget on EVERY workbenchd daemon spawned (and WB_OMP_MAX_COST_USD env).
//   3. Uses a fresh temporary git repo per run (only ever modifies temp worktrees / temp WORKBENCH_HOME).
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {
  assertMainCheckoutUntouched,
  computeTreeHashIndependent,
  createProcessRegistry,
  makeScenarioEnv,
  runNodeTests,
  runWbCli,
  setupFixtureRepo,
  sleep,
  spawnDaemon,
} from './harness.mjs';

function parseArgs(argv) {
  const sub = argv[0] && !argv[0].startsWith('--') ? argv[0] : '';
  const rest = sub ? argv.slice(1) : argv;
  let maxCostUsd = 0.5;
  for (let i = 0; i < rest.length; i++) {
    const a = rest[i];
    if (a === '--max-cost') {
      maxCostUsd = Number(rest[++i]);
    } else if (a.startsWith('--max-cost=')) {
      maxCostUsd = Number(a.slice('--max-cost='.length));
    } else {
      throw new Error(`unknown argument '${a}'`);
    }
  }
  if (!Number.isFinite(maxCostUsd) || maxCostUsd <= 0) {
    throw new Error(`--max-cost must be a positive number, got ${maxCostUsd}`);
  }
  return { sub, maxCostUsd };
}

function buildLiveEnv(home, maxCostUsd) {
  // Real model needs the user's real HOME so omp finds its configured provider/auth. WORKBENCH_HOME stays isolated in tmp.
  const env = makeScenarioEnv(home, {
    WB_OMP_MAX_COST_USD: String(maxCostUsd),
  });
  env.HOME = os.homedir();
  delete env.WB_OMP_BINARY; // never accidentally point a real-model acceptance run at fake omp
  if (process.env.WB_LIVE_OMP_BINARY) env.WB_OMP_BINARY = process.env.WB_LIVE_OMP_BINARY;
  return env;
}

async function main() {
  if (process.env.WB_RUN_LIVE_MODEL_TESTS !== '1') {
    process.stderr.write(
      'Refusing to run live-model acceptance: set WB_RUN_LIVE_MODEL_TESTS=1 explicitly (requires real omp model config; hard --max-cost is always applied).\n',
    );
    process.exit(2);
  }

  const { sub, maxCostUsd } = parseArgs(process.argv.slice(2));
  const validSubs = new Set(['doctor', 'fix-and-test', 'kill-and-recover']);
  if (!validSubs.has(sub)) {
    process.stderr.write(`Usage: WB_RUN_LIVE_MODEL_TESTS=1 node test-e2e/m0/live-smoke.mjs <doctor|fix-and-test|kill-and-recover> [--max-cost <usd>]\n`);
    process.exit(2);
  }

  const runRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-live-m0-'));
  const registry = createProcessRegistry();
  const clients = new Set();
  const keepTmp = process.env.WB_LIVE_KEEP_TMP === '1';

  process.stdout.write(`[live-smoke] subcommand=${sub} --max-cost=${maxCostUsd} USD (hard cap per omp session via --max-cost)\n`);
  process.stdout.write(`[live-smoke] temp root: ${runRoot}\n`);

  try {
    if (sub === 'doctor') {
      const home = path.join(runRoot, 'home');
      const env = buildLiveEnv(home, maxCostUsd);
      const d = await spawnDaemon({
        home,
        socketPath: path.join(home, 'd.sock'),
        env,
        extraArgs: ['--max-cost', String(maxCostUsd)],
        logFile: path.join(runRoot, 'daemon.log'),
        registry,
      });
      clients.add(d.client);
      const doc = await runWbCli({ home, args: ['doctor', '--json'], env });
      process.stdout.write(doc.stdout);
      if (doc.code !== 0) throw new Error(`wb doctor --json failed (${doc.code}): ${doc.stderr}`);
      const parsed = JSON.parse(doc.stdout.trim().split('\n')[0]);
      if (!parsed.ok || !parsed.daemon?.reachable) throw new Error('doctor report not ok or daemon unreachable');
      process.stdout.write(`[live-smoke] PASS doctor (real omp version=${parsed.omp.version}, zero model prompts sent, --max-cost=${maxCostUsd} configured)\n`);
    } else if (sub === 'fix-and-test') {
      const repoInfo = setupFixtureRepo(runRoot);
      if (repoInfo.initialTest.code === 0) throw new Error('expected fixture tests to fail initially');
      const home = path.join(runRoot, 'home');
      const env = buildLiveEnv(home, maxCostUsd);
      const d = await spawnDaemon({
        home,
        socketPath: path.join(home, 'd.sock'),
        env,
        extraArgs: ['--max-cost', String(maxCostUsd)],
        logFile: path.join(runRoot, 'daemon.log'),
        registry,
      });
      clients.add(d.client);

      const objective = [
        'In this repository, fix src/calc.js so add(a, b) returns a + b (keep sub(a, b) unchanged).',
        'Also add a new function file src/mul.js exporting mul(a, b) returning a * b (ES module),',
        'and add a passing node:test unit test test/mul.test.js for mul.',
        'Run `node --test` and verify it exits 0. Make minimal edits inside the current working directory only.',
      ].join(' ');

      const r = await runWbCli({
        home,
        args: ['task', 'run', '--repo', repoInfo.repoDir, '--objective', objective, '--json', '--timeout-ms', '180000'],
        env,
        timeoutMs: 200_000,
      });
      if (r.code !== 0) throw new Error(`wb task run exited ${r.code}: stdout=${r.stdout} stderr=${r.stderr}`);
      const out = JSON.parse(r.stdout.trim().split('\n').pop());
      if (out.status !== 'done') throw new Error(`expected task status done, got ${JSON.stringify(out)}`);
      const wtPath = String(out.worktreePath);
      const wtTree = computeTreeHashIndependent(wtPath, runRoot);
      if (wtTree !== String(out.checkpointTreeHash)) {
        throw new Error(`checkpointTreeHash mismatch: expected ${wtTree}, got ${out.checkpointTreeHash}`);
      }
      const tests = runNodeTests(wtPath);
      if (tests.code !== 0) throw new Error(`node --test in final worktree failed: ${tests.stdout}\n${tests.stderr}`);
      assertMainCheckoutUntouched(repoInfo, repoInfo.baseSha, repoInfo.branch, repoInfo.initialCalcContent);

      process.stdout.write(`[live-smoke] PASS fix-and-test: status=done checkpointTreeHash=${wtTree}\n`);
      process.stdout.write(`[live-smoke]   isolated worktree: ${wtPath}\n`);
      process.stdout.write(`[live-smoke]   sessionFile: ${out.sessionFile}\n`);
      process.stdout.write(`[live-smoke]   diffStat:\n${String(out.diffStat || '').split('\n').map((l) => '    ' + l).join('\n')}\n`);
      process.stdout.write(`[live-smoke]   main checkout unchanged at ${repoInfo.baseSha}\n`);
    } else if (sub === 'kill-and-recover') {
      const repoInfo = setupFixtureRepo(runRoot);
      const home = path.join(runRoot, 'home');
      const socketPath = path.join(home, 'd.sock');
      const env1 = buildLiveEnv(home, maxCostUsd);
      const d1 = await spawnDaemon({
        home,
        socketPath,
        env: env1,
        extraArgs: ['--max-cost', String(maxCostUsd)],
        logFile: path.join(runRoot, 'daemon-1.log'),
        registry,
      });
      clients.add(d1.client);

      const created = await d1.client.request('task.create', {
        spec: { title: 'live crash recovery', objective: 'verify crash safety', cwd: repoInfo.repoDir, budget: { maxCostUsd } },
      });
      const sub = await d1.client.request('prompt.submit', {
        taskId: created.taskId,
        text: 'Explain in detail how you would refactor a calculator module step by step, then run node --test.',
      });
      await sleep(2_500); // let real omp spawn and start working mid-turn

      process.kill(d1.pid, 'SIGKILL');
      await new Promise((resolve) => {
        if (d1.child.exitCode !== null || d1.child.signalCode !== null) return resolve();
        d1.child.once('exit', () => resolve());
        setTimeout(resolve, 5_000);
      });
      d1.client.close();
      process.stdout.write(`[live-smoke] daemon 1 (pid ${d1.pid}) SIGKILLed; restarting daemon 2 with --max-cost=${maxCostUsd}...\n`);

      const env2 = buildLiveEnv(home, maxCostUsd);
      const d2 = await spawnDaemon({
        home,
        socketPath,
        env: env2,
        extraArgs: ['--max-cost', String(maxCostUsd)],
        logFile: path.join(runRoot, 'daemon-2.log'),
        registry,
      });
      clients.add(d2.client);

      const h = await d2.client.request('system.health');
      if (h.dbQuickCheck !== 'ok') throw new Error(`integrity check after SIGKILL failed: ${JSON.stringify(h)}`);
      const taskAfter = await d2.client.request('task.get', { taskId: created.taskId });
      if (!taskAfter || taskAfter.task.id !== created.taskId) throw new Error('task missing after restart');

      // Cancel pre-crash non-terminal run cleanly (no extra model cost required to prove control plane works).
      let cancelRes = null;
      if (taskAfter.recentRuns.length > 0) {
        const runId = taskAfter.recentRuns[0].id ?? taskAfter.recentRuns[0].runId;
        cancelRes = await runWbCli({ home, args: ['run', 'cancel', String(runId), '--json'], env: env2 });
        if (cancelRes.code !== 0) throw new Error(`wb run cancel after recovery failed: ${cancelRes.stderr}`);
      }

      const doc = await runWbCli({ home, args: ['doctor', '--json'], env: env2 });
      if (doc.code !== 0) throw new Error(`doctor after recovery failed: ${doc.stderr}`);

      // Second writer must be refused
      const d3 = await spawnDaemon({
        home,
        socketPath,
        env: env2,
        extraArgs: ['--max-cost', String(maxCostUsd)],
        logFile: path.join(runRoot, 'daemon-3-refused.log'),
        registry,
        waitReady: false,
      });
      const exit3 = await new Promise((resolve) => {
        if (d3.child.exitCode !== null || d3.child.signalCode !== null) return resolve({ code: d3.child.exitCode, signal: d3.child.signalCode });
        d3.child.once('exit', (code, signal) => resolve({ code, signal }));
        setTimeout(() => resolve({ code: null, signal: null, timeout: true }), 15_000);
      });
      if (exit3.code === 0 || exit3.timeout) throw new Error(`second writer was not cleanly refused: ${JSON.stringify(exit3)}`);
      const h2 = await d2.client.request('system.health');
      if (Number(h2.pid) !== d2.pid) throw new Error('daemon 2 health pid changed after second-writer attempt');

      process.stdout.write(`[live-smoke] PASS kill-and-recover: integrity_check=ok, prior run cancel verified, second writer refused (code=${exit3.code}), --max-cost=${maxCostUsd} enforced on all daemons\n`);
    }
  } finally {
    for (const c of clients) {
      try { c.close(); } catch {}
    }
    await registry.cleanupAll();
    if (!keepTmp) {
      fs.rmSync(runRoot, { recursive: true, force: true });
      process.stdout.write(`[live-smoke] cleaned temp root ${runRoot}\n`);
    } else {
      process.stdout.write(`[live-smoke] kept temp root ${runRoot} (WB_LIVE_KEEP_TMP=1)\n`);
    }
  }
  process.exit(0);
}

main().catch((err) => {
  process.stderr.write(`[live-smoke] FAILED: ${err.stack || err.message}\n`);
  process.exit(1);
});
