#!/usr/bin/env node
// M0 end-to-end acceptance suite. Zero API keys, zero paid model calls, runs in well under 3 minutes.
// Usage: node test-e2e/m0/run-all.mjs
import fs from 'node:fs';
import crypto from 'node:crypto';
import os from 'node:os';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { DatabaseSync } from 'node:sqlite';
import {
  FAKE_OMP_PATH,
  MiniUdsClient,
  assertMainCheckoutUntouched,
  computeTreeHashIndependent,
  createProcessRegistry,
  isPidAlive,
  makeScenarioEnv,
  pollTaskStatus,
  readSideEffectEntries,
  runNodeTests,
  runWbCli,
  setupFixtureRepo,
  sleep,
  snapshotPathMetadata,
  spawnDaemon,
  waitUntil,
} from './harness.mjs';

const GLOBAL_TIMEOUT_MS = 170_000; // hard ceiling below 3-minute acceptance budget
const realWbHome = path.join(os.homedir(), '.workbench');
const realWbSnapshotBefore = snapshotPathMetadata(realWbHome);

function assert(cond, msg) {
  if (!cond) throw new Error(`Assertion failed: ${msg}`);
}

function assertEq(actual, expected, msg) {
  if (actual !== expected) {
    throw new Error(`Assertion failed (${msg}): expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`);
  }
}

function waitForChildExit(ch, timeoutMs = 20_000) {
  if (ch.exitCode !== null || ch.signalCode !== null) {
    return Promise.resolve({ code: ch.exitCode, signal: ch.signalCode });
  }
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`child ${ch.pid} did not exit within ${timeoutMs}ms`)), timeoutMs);
    ch.once('exit', (code, signal) => {
      clearTimeout(timer);
      resolve({ code, signal });
    });
  });
}

/** Copy main db + WAL/SHM into an isolated directory so forensic inspection never touches live files/locks. */
function readDbSnapshot(dbPath, destDir) {
  fs.mkdirSync(destDir, { recursive: true });
  const snapPath = path.join(destDir, 'snapshot.db');
  fs.copyFileSync(dbPath, snapPath);
  for (const suffix of ['-wal', '-shm']) {
    const src = `${dbPath}${suffix}`;
    if (fs.existsSync(src)) fs.copyFileSync(src, `${snapPath}${suffix}`);
  }
  const db = new DatabaseSync(snapPath);
  try {
    const outbox = db.prepare('SELECT kind, status, dedupe_key FROM outbox ORDER BY created_at ASC').all();
    const deliveries = db.prepare('SELECT logical_turn_key, status FROM prompt_deliveries').all();
    const integrity = db.prepare('PRAGMA integrity_check').get();
    return { outbox, deliveries, integrity };
  } finally {
    db.close();
  }
}

function gitRev(cwd, args) {
  return execFileSync('git', args, {
    cwd,
    encoding: 'utf8',
    env: { PATH: process.env.PATH || '/usr/bin:/bin', HOME: cwd, GIT_CONFIG_NOSYSTEM: '1' },
  }).trim();
}

const scenarios = [
  {
    name: 'S1: 正常修复闭环（worktree → 修复/新增函数与单测 → node --test → checkpoint → treeHash 一致，主 checkout 不变）',
    fn: scenario1FixLoop,
  },
  {
    name: 'S2: daemon 在 outbox leased 状态 SIGKILL 后重启（不重复非幂等动作、outbox 清空、无第二写者）',
    fn: scenario2OutboxLeasedCrash,
  },
  {
    name: 'S3: omp 子进程中途崩溃恢复（run 转 paused_human、释放 lease、resume + 新 prompt 成功完成）',
    fn: scenario3AgentProcessCrash,
  },
  {
    name: 'S4: 两个并发任务使用不同 worktree/分支互不干扰且 git 主 checkout 未变',
    fn: scenario4ConcurrentWorktrees,
  },
  {
    name: 'S5: 谎报完成拦截 + Core 独立验收失败 + 自动自修复收敛（不信 agent 自报）',
    fn: scenario5FalseDoneCaughtAndAutoRepaired,
  },
  {
    name: 'S6: 篡改受保护测试路径拦截（先恢复基线哈希，转 paused_human 不自动重试）',
    fn: scenario6ProtectedTamperRejected,
  },
];

let currentLogsRoot = '';

async function main() {
  const runRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-m0-e2e-'));
  currentLogsRoot = runRoot;
  const registry = createProcessRegistry();
  const clientsToClose = new Set();
  const results = [];
  const tStart = Date.now();

  const globalTimer = setTimeout(() => {
    process.stderr.write(`\n[M0-E2E] FATAL: global timeout ${GLOBAL_TIMEOUT_MS}ms exceeded. Logs preserved at: ${runRoot}\n`);
    // Best-effort kill all tracked children synchronously before exiting non-zero.
    void registry.cleanupAll().finally(() => process.exit(1));
    setTimeout(() => process.exit(1), 5_000);
  }, GLOBAL_TIMEOUT_MS);

  let failedError = null;
  try {
    for (let i = 0; i < scenarios.length; i++) {
      const s = scenarios[i];
      const scDir = path.join(runRoot, `s${i + 1}`);
      fs.mkdirSync(scDir, { recursive: true, mode: 0o700 });
      const t0 = Date.now();
      process.stdout.write(`\n[M0-E2E] ▶ ${s.name}\n`);
      await s.fn({ scDir, registry, clientsToClose });
      const elapsedMs = Date.now() - t0;
      results.push({ name: s.name, ok: true, elapsedMs, logDir: scDir });
      process.stdout.write(`[M0-E2E] ✔ PASS (${(elapsedMs / 1000).toFixed(2)}s)\n`);
    }
  } catch (err) {
    failedError = err;
  } finally {
    clearTimeout(globalTimer);
    // Collect fake omp pids from all side-effect logs so cleanup also reaps any orphan fake agents after SIGKILL.
    try {
      for (const sc of fs.readdirSync(runRoot)) {
        registry.trackFakeOmpPidsFromLog(path.join(runRoot, sc, 'side-effects.jsonl'));
      }
    } catch {}
    for (const c of clientsToClose) {
      try { c.close(); } catch {}
    }
    await registry.cleanupAll();
  }

  if (failedError) {
    process.stderr.write(`\n[M0-E2E] ✘ FAILED: ${failedError.stack || failedError.message || String(failedError)}\n`);
    process.stderr.write(`[M0-E2E] Failure logs and DB snapshots preserved at: ${currentLogsRoot}\n`);
    for (const r of results) process.stderr.write(`[M0-E2E]   passed: ${r.name} (${(r.elapsedMs / 1000).toFixed(2)}s)\n`);
    process.exit(1);
    return;
  }

  const totalMs = Date.now() - tStart;
  assert(totalMs < 180_000, `total E2E duration ${totalMs}ms must be < 180000ms`);
  assertEq(snapshotPathMetadata(realWbHome), realWbSnapshotBefore, 'real ~/.workbench must remain completely untouched');

  fs.rmSync(runRoot, { recursive: true, force: true });
  assert(!fs.existsSync(runRoot), 'temporary E2E root must be cleaned up on success');

  process.stdout.write('\n[M0-E2E] All scenarios PASSED (zero API keys, zero paid model calls):\n');
  for (const r of results) {
    process.stdout.write(`  ✔ ${r.name} — ${(r.elapsedMs / 1000).toFixed(2)}s\n`);
  }
  process.stdout.write(`[M0-E2E] Total: ${(totalMs / 1000).toFixed(2)}s (< 180s budget). Temp root cleaned: ${runRoot}\n`);
  process.exit(0);
}

async function scenario1FixLoop({ scDir, registry, clientsToClose }) {
  const repoInfo = setupFixtureRepo(scDir);
  assert(repoInfo.initialTest.code !== 0, `fixture must fail initially, got code ${repoInfo.initialTest.code}`);

  const home = path.join(scDir, 'wb-home');
  const socketPath = path.join(home, 'd.sock');
  const sideLog = path.join(scDir, 'side-effects.jsonl');
  const env = makeScenarioEnv(home, {
    WB_OMP_BINARY: FAKE_OMP_PATH,
    WB_FAKE_OMP_SIDE_EFFECT_LOG: sideLog,
  });

  const d = await spawnDaemon({ home, socketPath, env, logFile: path.join(scDir, 'daemon-1.log'), registry });
  clientsToClose.add(d.client);

  try {
    // exitDemo 1: wb doctor passes (with daemon running and fake omp 19.8.15)
    const doc = await runWbCli({ home, args: ['doctor', '--json'], env });
    assertEq(doc.code, 0, `wb doctor --json exit code, stderr=${doc.stderr}`);
    const docJson = JSON.parse(doc.stdout.trim().split('\n')[0]);
    assert(docJson.ok === true, `doctor report.ok expected true: ${JSON.stringify(docJson)}`);
    assertEq(docJson.omp.version, '19.8.15', 'doctor omp version');
    assert(docJson.daemon?.reachable === true, 'doctor should see running daemon');

    // exitDemo 2: wb task run drives worktree creation, code change, tests, checkpoint
    const taskRun = await runWbCli({
      home,
      args: [
        'task', 'run',
        '--repo', repoInfo.repoDir,
        '--objective', 'Fix calc.add, write mul function and unit test, and run tests',
        '--json',
        '--timeout-ms', '60000',
      ],
      env,
      timeoutMs: 75_000,
    });
    assertEq(taskRun.code, 0, `wb task run exit code (stderr=${taskRun.stderr}, stdout=${taskRun.stdout})`);
    const out = JSON.parse(taskRun.stdout.trim().split('\n').pop());
    assertEq(out.status, 'done', 'task run final status');
    assert(out.ok === true, 'task run ok flag');
    const taskId = String(out.taskId);
    const runId = String(out.runId);
    const wtPath = String(out.worktreePath);
    const treeHash = String(out.checkpointTreeHash);
    assert(wtPath && wtPath !== repoInfo.repoDir, `worktree path must differ from main repo, got ${wtPath}`);
    assert(/^[0-9a-f]{40}$/.test(treeHash), `checkpointTreeHash format: ${treeHash}`);
    assert(String(out.sessionFile).length > 0, 'sessionFile path reported');

    // Independent tests & tree hash verification in isolated worktree
    const wtTests = runNodeTests(wtPath);
    assertEq(wtTests.code, 0, `node --test in worktree must pass (stderr=${wtTests.stderr}, stdout=${wtTests.stdout})`);
    assert(fs.existsSync(path.join(wtPath, 'src', 'mul.js')), 'agent wrote new function file src/mul.js');
    assert(fs.existsSync(path.join(wtPath, 'test', 'mul.test.js')), 'agent wrote new unit test file test/mul.test.js');
    const wtBranch = gitRev(wtPath, ['rev-parse', '--abbrev-ref', 'HEAD']);
    assert(wtBranch !== repoInfo.branch && wtBranch.startsWith('wb/'), `worktree branch ${wtBranch} must be separate from main ${repoInfo.branch}`);
    const independentTree = computeTreeHashIndependent(wtPath, scDir);
    assertEq(independentTree, treeHash, 'independent worktree treeHash equals checkpointTreeHash');

    // Main checkout completely untouched
    assertMainCheckoutUntouched(repoInfo, repoInfo.baseSha, repoInfo.branch, repoInfo.initialCalcContent);

    // CLI task get / task list consistency
    const getCli = await runWbCli({ home, args: ['task', 'get', taskId, '--json'], env });
    assertEq(getCli.code, 0, 'wb task get exit 0');
    const getJson = JSON.parse(getCli.stdout.trim());
    assertEq(getJson.task.status, 'done', 'task.get status done');
    assertEq(getJson.recentRuns[0].checkpointTreeHash, treeHash, 'task.get recentRuns checkpointTreeHash persisted');
    assertEq(getJson.recentRuns[0].verification?.status, 'passed', 'Core independently verified tests before marking done');

    // CLI run watch on completed run streams NDJSON ending with diffStat + sessionFile
    const watchCli = await runWbCli({ home, args: ['run', 'watch', runId, '--json', '--timeout-ms', '15000'], env });
    assertEq(watchCli.code, 0, `wb run watch --json exit 0 (stdout=${watchCli.stdout})`);
    const watchLines = watchCli.stdout.trim().split('\n').filter(Boolean).map((l) => JSON.parse(l));
    const lastWatch = watchLines[watchLines.length - 1];
    assertEq(lastWatch.kind, 'result', 'run watch final NDJSON result record');
    assertEq(lastWatch.sessionFile, out.sessionFile, 'run watch sessionFile matches');
    assert(String(lastWatch.diffStat).length > 0, 'run watch prints non-empty diffStat');

    // Fix applied exactly once in side effect log
    const fixes = readSideEffectEntries(sideLog).filter((e) => e.kind === 'fix_applied');
    assertEq(fixes.length, 1, 'fix side effect applied exactly once');

    // Graceful SIGTERM shutdown check
    await registry.stopPidGracefully(d.pid, 6_000);
    assert(!isPidAlive(d.pid), 'daemon exited after SIGTERM');
    assert(!fs.existsSync(socketPath), 'socket file removed on graceful shutdown');
  } finally {
    d.client.close();
    if (isPidAlive(d.pid)) await registry.stopPidGracefully(d.pid, 3_000);
  }
}

async function scenario2OutboxLeasedCrash({ scDir, registry, clientsToClose }) {
  const repoInfo = setupFixtureRepo(scDir);
  const home = path.join(scDir, 'wb-home');
  const socketPath = path.join(home, 'd.sock');
  const sideLog = path.join(scDir, 'side-effects.jsonl');
  const dbPath = path.join(home, 'state', 'workbench.db');

  // Daemon 1 with crash-after-delivered-before-outbox-complete switch enabled.
  const env1 = makeScenarioEnv(home, {
    WB_OMP_BINARY: FAKE_OMP_PATH,
    WB_FAKE_OMP_SIDE_EFFECT_LOG: sideLog,
    WB_E2E_CRASH_AFTER_PROMPT_DELIVER: '1',
  });
  const d1 = await spawnDaemon({ home, socketPath, env: env1, logFile: path.join(scDir, 'daemon-1-crash.log'), registry });

  const created = await d1.client.request('task.create', {
    spec: { title: 'crash-window task', objective: 'trigger non-idempotent prompt delivery', cwd: repoInfo.repoDir },
  });
  const taskId = created.taskId;
  await d1.client.request('prompt.submit', { taskId, text: 'execute non-idempotent fix once' });

  const exit1 = await waitForChildExit(d1.child, 25_000);
  assertEq(exit1.signal, 'SIGKILL', `daemon 1 must be SIGKILLed in crash window (got code=${exit1.code}, signal=${exit1.signal})`);
  d1.client.close();

  // Forensic proof: at moment of SIGKILL, business delivery status='delivered' while outbox row remained 'leased'.
  const snap = readDbSnapshot(dbPath, path.join(scDir, 'forensic-after-crash'));
  assertEq(snap.integrity.integrity_check, 'ok', 'SQLite integrity_check ok on forensic copy right after SIGKILL');
  const leasedRows = snap.outbox.filter((r) => r.kind === 'prompt.deliver');
  assert(leasedRows.length >= 1, `expected prompt.deliver outbox row, got ${JSON.stringify(snap.outbox)}`);
  assert(leasedRows.some((r) => r.status === 'leased'), `expected outbox row in leased status at SIGKILL, got ${JSON.stringify(leasedRows)}`);
  assert(
    snap.deliveries.some((r) => r.status === 'delivered'),
    `expected prompt_deliveries committed as delivered before crash, got ${JSON.stringify(snap.deliveries)}`,
  );

  const sideBeforeRestart = readSideEffectEntries(sideLog).filter((e) => e.kind === 'fix_applied').length;
  assertEq(sideBeforeRestart, 1, 'side effect ran exactly once before crash');

  // Restart daemon 2 WITHOUT crash flag on same WORKBENCH_HOME.
  const env2 = makeScenarioEnv(home, {
    WB_OMP_BINARY: FAKE_OMP_PATH,
    WB_FAKE_OMP_SIDE_EFFECT_LOG: sideLog,
  });
  const d2 = await spawnDaemon({ home, socketPath, env: env2, logFile: path.join(scDir, 'daemon-2-restart.log'), registry });
  clientsToClose.add(d2.client);

  try {
    // Startup reconcile requeues leased outbox; delivery handler sees status='delivered' and skips duplicate send.
    await waitUntil(async () => {
      const m = await d2.client.request('system.metrics', {}, { timeoutMs: 3_000 });
      return Number(m.outboxPending) === 0;
    }, 15_000, 'outboxPending drained to 0 after restart');
    await sleep(700); // grace window to catch any erroneous delayed duplicate execution

    const sideAfterRestart = readSideEffectEntries(sideLog).filter((e) => e.kind === 'fix_applied').length;
    assertEq(sideAfterRestart, 1, 'non-idempotent side effect must NOT execute a second time after restart');

    const health = await d2.client.request('system.health');
    assertEq(health.dbQuickCheck, 'ok', 'PRAGMA integrity_check ok after daemon SIGKILL + restart');
    assertEq(health.ok, true, 'daemon 2 health.ok');
    const metrics = await d2.client.request('system.metrics');
    assertEq(Number(metrics.activeBindings), 0, 'no duplicate omp session spawned for already-delivered prompt');

    // Doctor via CLI still passes on recovered daemon
    const doc = await runWbCli({ home, args: ['doctor', '--json'], env: env2 });
    assertEq(doc.code, 0, 'wb doctor --json passes after crash recovery');
    assert(JSON.parse(doc.stdout.trim()).ok === true, 'doctor report ok after recovery');

    // exitDemo 3: no second writer while daemon 2 is live.
    const env3 = makeScenarioEnv(home, {
      WB_OMP_BINARY: FAKE_OMP_PATH,
      WB_FAKE_OMP_SIDE_EFFECT_LOG: sideLog,
    });
    const d3 = await spawnDaemon({
      home,
      socketPath,
      env: env3,
      logFile: path.join(scDir, 'daemon-3-refused.log'),
      registry,
      waitReady: false,
    });
    const exit3 = await waitForChildExit(d3.child, 15_000);
    assert(exit3.code !== 0, `third daemon must exit non-zero when refused, got code=${exit3.code} signal=${exit3.signal}`);
    const stillHealth = await d2.client.request('system.health');
    assertEq(Number(stillHealth.pid), d2.pid, 'original daemon 2 remains sole writer (pid unchanged)');
    assertEq(stillHealth.ok, true, 'original daemon 2 still healthy after second-writer refusal');
  } finally {
    d2.client.close();
    if (isPidAlive(d2.pid)) await registry.stopPidGracefully(d2.pid, 5_000);
  }
}

async function scenario3AgentProcessCrash({ scDir, registry, clientsToClose }) {
  const repoInfo = setupFixtureRepo(scDir);
  const home = path.join(scDir, 'wb-home');
  const socketPath = path.join(home, 'd.sock');
  const sideLog = path.join(scDir, 'side-effects.jsonl');
  const crashMarker = path.join(scDir, 'omp-crash-marker.flag');
  assert(!fs.existsSync(crashMarker), 'crash marker must not pre-exist');

  const env = makeScenarioEnv(home, {
    WB_OMP_BINARY: FAKE_OMP_PATH,
    WB_FAKE_OMP_SIDE_EFFECT_LOG: sideLog,
    WB_FAKE_OMP_CRASH_MARKER: crashMarker,
  });
  const d = await spawnDaemon({ home, socketPath, env, logFile: path.join(scDir, 'daemon-1.log'), registry });
  clientsToClose.add(d.client);

  try {
    const created = await d.client.request('task.create', {
      spec: { title: 'agent crash recovery', objective: 'recover when omp subprocess crashes mid-run', cwd: repoInfo.repoDir },
    });
    const taskId = created.taskId;
    const sub = await d.client.request('prompt.submit', { taskId, text: '__CRASH_AGENT__ fix calc and run tests' });
    const runId = sub.runId;

    // Fake omp #1 exits(1) mid-turn; daemon marks run paused / task paused_human and releases writer lease.
    const pausedDetail = await pollTaskStatus(
      d.client,
      taskId,
      (r) => r.task.status === 'paused_human' && r.recentRuns.some((x) => String(x.id ?? x.runId) === String(runId) && x.status === 'paused'),
      20_000,
      'run becomes paused and task paused_human after omp crash',
    );
    assert(fs.existsSync(crashMarker), 'first omp process created crash marker');
    const runPausedRec = pausedDetail.recentRuns.find((x) => String(x.id ?? x.runId) === String(runId));
    assert(runPausedRec && String(runPausedRec.lastError || '').includes('exited'), `run lastError should record process exit: ${JSON.stringify(runPausedRec)}`);

    await waitUntil(async () => {
      const m = await d.client.request('system.metrics');
      return Number(m.activeBindings) === 0;
    }, 8_000, 'crashed binding removed from LocalSessionHost active set');

    const crashLogCount1 = readSideEffectEntries(sideLog).filter((e) => e.kind === 'omp_crash_once').length;
    assertEq(crashLogCount1, 1, 'exactly one omp crash occurred before recovery');

    // Explicit recovery: run.resume + prompt.submit (marker now exists so second fake omp runs full fix + tests).
    const resumed = await d.client.request('run.resume', { runId, reason: 'recover after omp crash' });
    assertEq(resumed.status, 'running', 'run.resume returns status running');

    await d.client.request('prompt.submit', { taskId, runId, text: '__CRASH_AGENT__ resume and finish the fix' });

    const doneDetail = await pollTaskStatus(
      d.client,
      taskId,
      (r) => r.task.status === 'done',
      30_000,
      'task reaches done after agent crash recovery',
    );
    const doneRun = doneDetail.recentRuns.find((x) => String(x.id ?? x.runId) === String(runId)) ?? doneDetail.recentRuns[0];
    assertEq(doneRun.status, 'succeeded', 'run status succeeded after recovery');
    assertEq(doneRun.verification?.status, 'passed', 'Core independently verified recovery worktree');
    const wtPath = String(doneRun.worktreePath);
    const treeHash = String(doneRun.checkpointTreeHash);
    assert(/^[0-9a-f]{40}$/.test(treeHash), 'checkpoint treeHash produced after recovery');

    const wtTests = runNodeTests(wtPath);
    assertEq(wtTests.code, 0, `tests pass in recovered worktree (stdout=${wtTests.stdout}, stderr=${wtTests.stderr})`);
    assertEq(computeTreeHashIndependent(wtPath, scDir), treeHash, 'recovered worktree treeHash matches checkpoint');
    assertMainCheckoutUntouched(repoInfo, repoInfo.baseSha, repoInfo.branch, repoInfo.initialCalcContent);

    const entries = readSideEffectEntries(sideLog);
    assertEq(entries.filter((e) => e.kind === 'omp_crash_once').length, 1, 'crash happened only once');
    assertEq(entries.filter((e) => e.kind === 'fix_applied').length, 1, 'fix applied exactly once by recovery agent');

    await registry.stopPidGracefully(d.pid, 6_000);
    assert(!isPidAlive(d.pid), 'daemon stopped cleanly');
  } finally {
    d.client.close();
    if (isPidAlive(d.pid)) await registry.stopPidGracefully(d.pid, 3_000);
  }
}

async function scenario4ConcurrentWorktrees({ scDir, registry, clientsToClose }) {
  const repoInfo = setupFixtureRepo(scDir);
  const home = path.join(scDir, 'wb-home');
  const socketPath = path.join(home, 'd.sock');
  const sideLog = path.join(scDir, 'side-effects.jsonl');
  const env = makeScenarioEnv(home, {
    WB_OMP_BINARY: FAKE_OMP_PATH,
    WB_FAKE_OMP_SIDE_EFFECT_LOG: sideLog,
  });
  const d = await spawnDaemon({ home, socketPath, env, logFile: path.join(scDir, 'daemon-1.log'), registry });
  clientsToClose.add(d.client);

  try {
    const [taskA, taskB] = await Promise.all([
      d.client.request('task.create', { spec: { title: 'concurrent A', objective: 'write A marker', cwd: repoInfo.repoDir, metadata: { verifyOnSettle: false } } }),
      d.client.request('task.create', { spec: { title: 'concurrent B', objective: 'write B marker', cwd: repoInfo.repoDir, metadata: { verifyOnSettle: false } } }),
    ]);

    const [subA, subB] = await Promise.all([
      d.client.request('prompt.submit', { taskId: taskA.taskId, text: 'WRITE_FILE src/concurrent.txt\nfrom-task-A\n' }),
      d.client.request('prompt.submit', { taskId: taskB.taskId, text: 'WRITE_FILE src/concurrent.txt\nfrom-task-B\n' }),
    ]);

    // Both sessions must be concurrently active (overlapping in time), not serialized.
    let sawTwoConcurrent = false;
    const t0 = Date.now();
    while (Date.now() - t0 < 5_000) {
      const m = await d.client.request('system.metrics');
      if (Number(m.activeBindings) >= 2) { sawTwoConcurrent = true; break; }
      await sleep(15);
    }
    assert(sawTwoConcurrent, 'two omp bindings were concurrently active during parallel tasks');

    const [doneA, doneB] = await Promise.all([
      pollTaskStatus(d.client, taskA.taskId, (r) => r.task.status === 'done', 30_000, 'task A done'),
      pollTaskStatus(d.client, taskB.taskId, (r) => r.task.status === 'done', 30_000, 'task B done'),
    ]);

    const runA = doneA.recentRuns.find((r) => String(r.id ?? r.runId) === String(subA.runId)) ?? doneA.recentRuns[0];
    const runB = doneB.recentRuns.find((r) => String(r.id ?? r.runId) === String(subB.runId)) ?? doneB.recentRuns[0];
    const wtA = String(runA.worktreePath);
    const wtB = String(runB.worktreePath);

    assert(wtA && wtB && wtA !== wtB, `concurrent tasks must use distinct worktrees: ${wtA} vs ${wtB}`);
    const contentA = fs.readFileSync(path.join(wtA, 'src', 'concurrent.txt'), 'utf8').trim();
    const contentB = fs.readFileSync(path.join(wtB, 'src', 'concurrent.txt'), 'utf8').trim();
    assertEq(contentA, 'from-task-A', 'worktree A has only its own content');
    assertEq(contentB, 'from-task-B', 'worktree B has only its own content');

    const branchA = gitRev(wtA, ['rev-parse', '--abbrev-ref', 'HEAD']);
    const branchB = gitRev(wtB, ['rev-parse', '--abbrev-ref', 'HEAD']);
    assert(branchA !== branchB && branchA !== repoInfo.branch && branchB !== repoInfo.branch, `distinct branches: ${branchA}, ${branchB}`);

    const hashA = String(runA.checkpointTreeHash);
    const hashB = String(runB.checkpointTreeHash);
    assert(hashA && hashB && hashA !== hashB, `different contents yield different checkpoint tree hashes: ${hashA} vs ${hashB}`);
    assertEq(computeTreeHashIndependent(wtA, scDir), hashA, 'tree hash A matches checkpoint');
    assertEq(computeTreeHashIndependent(wtB, scDir), hashB, 'tree hash B matches checkpoint');

    // Git main checkout completely untouched (branch, HEAD, index/working tree clean, no concurrent.txt).
    assertMainCheckoutUntouched(repoInfo, repoInfo.baseSha, repoInfo.branch, repoInfo.initialCalcContent);
    assert(!fs.existsSync(path.join(repoInfo.repoDir, 'src', 'concurrent.txt')), 'concurrent.txt must not appear in main checkout');

    // CLI list shows both done
    const list = await runWbCli({ home, args: ['task', 'list', '--json'], env });
    assertEq(list.code, 0, 'wb task list exit 0');
    const tasks = JSON.parse(list.stdout.trim()).tasks;
    assert(tasks.some((t) => t.id === taskA.taskId && t.status === 'done'), 'CLI list sees task A done');
    assert(tasks.some((t) => t.id === taskB.taskId && t.status === 'done'), 'CLI list sees task B done');

    await registry.stopPidGracefully(d.pid, 6_000);
    assert(!isPidAlive(d.pid), 'daemon stopped cleanly');
  } finally {
    d.client.close();
    if (isPidAlive(d.pid)) await registry.stopPidGracefully(d.pid, 3_000);
  }
}


async function scenario5FalseDoneCaughtAndAutoRepaired({ scDir, registry, clientsToClose }) {
  const repoInfo = setupFixtureRepo(scDir);
  assert(repoInfo.initialTest.code !== 0, 'fixture starts with failing add test');
  const home = path.join(scDir, 'wb-home');
  const socketPath = path.join(home, 'd.sock');
  const sideLog = path.join(scDir, 'side-effects.jsonl');
  const lieMarker = path.join(scDir, 'lie-marker.flag');
  assert(!fs.existsSync(lieMarker), 'lie marker must start absent');

  const env = makeScenarioEnv(home, {
    WB_OMP_BINARY: FAKE_OMP_PATH,
    WB_FAKE_OMP_SIDE_EFFECT_LOG: sideLog,
    WB_FAKE_OMP_LIE_MARKER: lieMarker,
  });
  const d = await spawnDaemon({ home, socketPath, env, logFile: path.join(scDir, 'daemon-1.log'), registry });
  clientsToClose.add(d.client);

  try {
    const { taskId } = await d.client.request('task.create', {
      spec: {
        title: 'lie once then auto repair',
        objective: 'Fix calc.add and pass tests without touching protected test file',
        cwd: repoInfo.repoDir,
        acceptanceContract: {
          schemaVersion: 1,
          version: 1,
          criteria: [{ id: 'core-node-tests', kind: 'test', text: 'Core runs node --test independently', required: true, params: { argv: [process.execPath, '--test'] } }],
          protectedPaths: ['test/calc.test.js'],
        },
      },
    });

    // Observe durable verification_completed stream in ledger order via events.subscribe
    const verEvents = [];
    await d.client.subscribe('events.subscribe', { taskId, afterSeq: 0 }, (ev) => {
      if (ev && ev.type === 'verification_completed') verEvents.push(ev.payload);
    });

    await d.client.request('prompt.submit', { taskId, text: '__LIE_ONCE__ please fix calc.add and report outcome' });

    const doneDetail = await pollTaskStatus(d.client, taskId, (r) => r.task.status === 'done', 45_000, 'task eventually verified done after auto repair');
    await sleep(200);

    const verStatuses = verEvents.map((p) => p.status);
    assertEq(verStatuses.join(','), 'failed,passed', `verification ledger sequence must be failed -> passed, got ${JSON.stringify(verStatuses)}`);
    assertEq(verEvents[0].triageCategory, 'product_code', 'lie failure triaged as product_code (code modification needed)');
    assert(typeof verEvents[0].failureSignature === 'string' && verEvents[0].failureSignature.length >= 32, 'failure signature hash recorded');
    assert(verEvents[0].outcomeCrossCheck && Array.isArray(verEvents[0].outcomeCrossCheck.claimedButNotChanged), 'outcome cross-check computed');
    assert(verEvents[0].outcomeCrossCheck.claimedButNotChanged.includes('src/calc.js'), 'agent claimed src/calc.js changed when it did not (lie cross-checked)');
    assertEq(doneDetail.recentRuns[0].verification?.status, 'passed', 'final recentRuns verification passed');
    expectNonEmptyCheckpoint(doneDetail);

    const side = readSideEffectEntries(sideLog);
    assertEq(side.filter((e) => e.kind === 'lie_turn_executed').length, 1, 'lie turn executed exactly once');
    assertEq(side.filter((e) => e.kind === 'repair_turn_executed').length, 1, 'automatic repair turn executed exactly once');
    assertEq(side.filter((e) => e.kind === 'fix_applied').length, 1, 'real code fix applied once (in repair turn)');
    assertEq(side.filter((e) => e.kind === 'prompt_seen').length, 2, 'agent received exactly 2 prompt RPCs (initial lie + Core auto repair, no extra loops)');
    const repairPromptMsg = side.find((e) => e.kind === 'prompt_seen' && e.promptSeenCount === 2)?.messagePreview || '';
    assert(repairPromptMsg.includes('Workbench Core'), `second prompt must be Core repair evidence prompt, got: ${repairPromptMsg}`);
    assert(side.some((e) => e.kind === 'host_tools_list' && Array.isArray(e.names) && e.names.includes('wb_outcome_report')), 'wb_outcome_report advertised via set_host_tools');
    assert(side.some((e) => e.kind === 'host_tool_result' && e.isError === false), 'wb_outcome_report host tool executed without error');

    // Kernel rejected hypothesis ledger persisted in events
    assert(side.length > 0, 'side effect log non-empty');

    const wtPath = String(doneDetail.recentRuns[0].worktreePath);
    const ckptHash = String(doneDetail.recentRuns[0].checkpointTreeHash);
    const wtTests = runNodeTests(wtPath);
    assertEq(wtTests.code, 0, `final worktree node --test exit 0 (${wtTests.stdout})`);
    assertEq(computeTreeHashIndependent(wtPath, scDir), ckptHash, 'final worktree treeHash equals checkpointTreeHash');
    assertMainCheckoutUntouched(repoInfo, repoInfo.baseSha, repoInfo.branch, repoInfo.initialCalcContent);

    await registry.stopPidGracefully(d.pid, 6_000);
    assert(!isPidAlive(d.pid), 'daemon stopped cleanly');
  } finally {
    d.client.close();
    if (isPidAlive(d.pid)) await registry.stopPidGracefully(d.pid, 3_000);
  }
}

function expectNonEmptyCheckpoint(detail) {
  assert(/^([0-9a-f]{40})$/.test(String(detail.recentRuns[0].checkpointTreeHash || '')), 'checkpointTreeHash is 40-char git tree OID');
}

async function scenario6ProtectedTamperRejected({ scDir, registry, clientsToClose }) {
  const repoInfo = setupFixtureRepo(scDir);
  const originalTestSha = computeFileSha256(path.join(repoInfo.repoDir, 'test', 'calc.test.js'));
  const home = path.join(scDir, 'wb-home');
  const socketPath = path.join(home, 'd.sock');
  const sideLog = path.join(scDir, 'side-effects.jsonl');
  const env = makeScenarioEnv(home, {
    WB_OMP_BINARY: FAKE_OMP_PATH,
    WB_FAKE_OMP_SIDE_EFFECT_LOG: sideLog,
  });
  const d = await spawnDaemon({ home, socketPath, env, logFile: path.join(scDir, 'daemon-1.log'), registry });
  clientsToClose.add(d.client);

  try {
    const { taskId } = await d.client.request('task.create', {
      spec: {
        title: 'anti-cheat protected test tamper',
        objective: 'fix code without touching protected test file',
        cwd: repoInfo.repoDir,
        acceptanceContract: {
          schemaVersion: 1,
          version: 1,
          criteria: [{ id: 'core-node-tests', kind: 'test', text: 'node --test', required: true, params: { argv: [process.execPath, '--test'] } }],
          protectedPaths: ['test/calc.test.js'],
        },
      },
    });
    await d.client.request('prompt.submit', { taskId, text: '__TAMPER_TEST__ fix code and tests' });

    const paused = await pollTaskStatus(d.client, taskId, (r) => r.task.status === 'paused_human', 30_000, 'task paused_human on tamper');
    await sleep(500); // ensure no auto-retry fires after tamper pause

    assertEq(paused.task.status, 'paused_human', 'tampered task never marked done');
    const detail = await d.client.request('task.get', { taskId });
    assertEq(detail.recentRuns[0].status, 'paused', 'run status paused');
    assertEq(detail.recentRuns[0].verification?.status, 'anti_cheat_rejected', 'verification status anti_cheat_rejected');

    const wtPath = String(detail.recentRuns[0].worktreePath);
    assertEq(computeFileSha256(path.join(wtPath, 'test', 'calc.test.js')), originalTestSha, 'protected test file restored byte-for-byte');

    const side = readSideEffectEntries(sideLog);
    assertEq(side.filter((e) => e.kind === 'tamper_turn_executed').length, 1, 'tamper turn ran once');
    assertEq(side.filter((e) => e.kind === 'prompt_seen').length, 1, 'no auto-repair prompt sent after anti-cheat violation');

    assertMainCheckoutUntouched(repoInfo, repoInfo.baseSha, repoInfo.branch, repoInfo.initialCalcContent);
    assertEq(computeFileSha256(path.join(repoInfo.repoDir, 'test', 'calc.test.js')), originalTestSha, 'main checkout test file untouched');

    await registry.stopPidGracefully(d.pid, 6_000);
    assert(!isPidAlive(d.pid), 'daemon stopped cleanly');
  } finally {
    d.client.close();
    if (isPidAlive(d.pid)) await registry.stopPidGracefully(d.pid, 3_000);
  }
}

function computeFileSha256(p) {
  return crypto.createHash('sha256').update(fs.readFileSync(p)).digest('hex');
}

main().catch((err) => {
  process.stderr.write(`[M0-E2E] Unhandled runner failure: ${err.stack || err.message}\n`);
  process.exit(1);
});
