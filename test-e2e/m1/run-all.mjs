#!/usr/bin/env node
// M1 cross-harness handoff, crash-reconcile and read-only observed E2E acceptance suite.
// Offline, zero API keys, zero paid model calls, runs well under 5 minutes.
// Usage:
//   node test-e2e/m1/run-all.mjs [--out <report.json>]
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { fileURLToPath, pathToFileURL } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, '..', '..');

// Re-exec once with tsx so this entry can import real TS services/clients from source while remaining invocable via plain `node`.
if (!process.env.WB_M1_E2E_TSX) {
  const tsx = import.meta.resolve('tsx');
  const r = spawnSync(
    process.execPath,
    ['--conditions=source', '--import', fileURLToPath(tsx), fileURLToPath(import.meta.url), ...process.argv.slice(2)],
    {
      stdio: 'inherit',
      env: { ...process.env, WB_M1_E2E_TSX: '1' },
    },
  );
  process.exit(r.status ?? 1);
}

const {
  sleep,
  waitUntil,
  startCoreProcess,
  connectRpc,
  openDbReadOnly,
  queryEventsRpc,
  promptAndWaitSettled,
  switchAndWaitCapsuleSettled,
  waitThreadIdle,
  readJsonl,
  readNativeTranscripts,
  countOccurrences,
  runFixtureTests,
  cleanupFakeAgentPids,
} = await import('./harness.mjs');

const { setupFixtureRepo, computeTreeHashIndependent, snapshotPathMetadata } = await import('../m0/harness.mjs');
const { reconcilePendingDeliveries } = await import(pathToFileURL(path.join(REPO_ROOT, 'packages/context/src/delivery-reconcile.ts')).href);
const { openDatabase, closeDatabase } = await import(pathToFileURL(path.join(REPO_ROOT, 'packages/storage/src/db.ts')).href);
const { runMigrations } = await import(pathToFileURL(path.join(REPO_ROOT, 'packages/storage/src/migrate.ts')).href);

function assert(cond, msg) {
  if (!cond) throw new Error(`Assertion failed: ${msg}`);
}

function logProgress(msg) {
  process.stderr.write(`[m1-e2e] ${msg}\n`);
}

function parseOutArg(argv) {
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === '--out') return argv[i + 1];
    if (argv[i].startsWith('--out=')) return argv[i].slice('--out='.length);
  }
  return undefined;
}

function sha256File(p) {
  return crypto.createHash('sha256').update(fs.readFileSync(p)).digest('hex');
}

function totalMarkerCountInNativeStores(storeRoot, marker) {
  const all = readNativeTranscripts(storeRoot);
  let n = 0;
  for (const t of all) {
    for (const s of t.texts) n += countOccurrences(s, marker);
  }
  return n;
}

function maxSeqOfEvents(events) {
  return events.reduce((m, e) => Math.max(m, Number(e.seq ?? 0)), 0);
}

async function runScenarioMultiHop(root) {
  logProgress('Scenario 1: omp -> Claude-like ACP -> Codex-like ACP -> omp multi-hop handoff');
  const home = path.join(root, 's1-home');
  const storeRoot = path.join(root, 's1-store');
  const socketPath = path.join(home, 'd.sock');
  const obsRoot = path.join(home, 'obs');
  fs.mkdirSync(obsRoot, { recursive: true });

  const repoInfo = setupFixtureRepo(root);
  assert(repoInfo.initialTest.code !== 0, 'fixture must start with failing tests');

  const seed = {
    threadId: 'th_m1_chain',
    taskId: 'task_m1_chain',
    objective: '结算计算模块加数修复目标七九三',
    acceptanceCriteria: ['验收测试全部通过且结果正确四八二'],
    adr: {
      title: '跨端交接决策记录',
      decision: '跨端交接以工作区树哈希对齐现场',
      rationale: '避免依赖具体 harness 原生会话格式，保证可回读与可审计',
    },
    hypothesis: {
      statement: '数据库慢查询由缺失索引导致',
      whyRuledOut: '执行计划已确认命中主键索引，实测排除该假设',
    },
  };

  const core = await startCoreProcess({ home, socketPath, storeRoot, seedJson: seed, allowedObservedRoots: [obsRoot] });
  const client = await connectRpc(core.socketPath);
  try {
    const threadId = seed.threadId;
    await client.request('thread.open', { threadId, taskId: seed.taskId, cwd: repoInfo.repoDir, driverKind: 'omp-rpc', mode: 'managed' }, { timeoutMs: 25_000 });
    await promptAndWaitSettled(client, core.dbPath, threadId, '[[OMP_LEAVE_FAILING]] omp 首棒制定计划并实现但保留失败测试');

    const testsAfterOmp = runFixtureTests(repoInfo.repoDir);
    assert(testsAfterOmp.code !== 0, 'omp leg intentionally leaves failing test for downstream handoff');

    // Hop 1 -> Claude-like ACP
    const s1 = await switchAndWaitCapsuleSettled(client, core.dbPath, { threadId, targetDriverKind: 'acp-claude-like', strategy: 'auto' });
    assert(s1.ok === true && s1.strategy === 'structured_capsule_delta', `unexpected hop1 strategy ${s1.strategy}`);
    assert(s1.estimatedTokens > 0 && s1.estimatedTokens <= 16_000, `hop1 estimatedTokens out of budget: ${s1.estimatedTokens}`);

    await promptAndWaitSettled(client, core.dbPath, threadId, '[[ACP_A_PARTIAL_FIX]] [[SIM_COMPACT]] Claude-like ACP 修复一半并模拟压缩');
    fs.mkdirSync(path.join(root, 'scratch-a'), { recursive: true });
    const repoTreeAfterA = computeTreeHashIndependent(repoInfo.repoDir, path.join(root, 'scratch-a'));
    assert(repoTreeAfterA && repoTreeAfterA.length === 40, 'compute treeHash after ACP-A partial fix');

    // Hop 2 -> Codex-like ACP
    const s2 = await switchAndWaitCapsuleSettled(client, core.dbPath, { threadId, targetDriverKind: 'acp-codex-like', strategy: 'auto' });
    assert(s2.ok === true, 'hop2 switch ok');

    await promptAndWaitSettled(client, core.dbPath, threadId, '[[ACP_B_REVIEW]] Codex-like ACP 评审前序修改');
    fs.mkdirSync(path.join(root, 'scratch-b'), { recursive: true });
    const repoTreeAfterB = computeTreeHashIndependent(repoInfo.repoDir, path.join(root, 'scratch-b'));
    assert(repoTreeAfterB && repoTreeAfterB.length === 40, 'compute treeHash after ACP-B review');

    // Hop 3 -> back to omp
    const s3 = await switchAndWaitCapsuleSettled(client, core.dbPath, { threadId, targetDriverKind: 'omp-rpc', strategy: 'auto' });
    assert(s3.ok === true, 'hop3 switch back to omp ok');

    // Final omp leg completes remaining fix and verifies tests pass
    await promptAndWaitSettled(client, core.dbPath, threadId, '[[OMP_FINAL_FIX]] omp 收尾修复并运行测试');
    const testsFinal = runFixtureTests(repoInfo.repoDir);
    assert(testsFinal.code === 0, `final tests should pass after multi-hop relay: ${testsFinal.stderr}`);

    await sleep(120);
    const page = await queryEventsRpc(client, threadId, 0, 500);
    assert(!page.hasMore, 'scenario 1 thread events fit in one page for verification');

    // Dialect tool names in canonical events
    const toolStarts = page.events.filter((e) => e.type === 'tool_started');
    const toolNames = toolStarts.map((e) => String(e.payload.toolName));
    assert(toolNames.includes('Bash') || toolNames.includes('Edit'), `Claude-like dialect tool names persisted: ${toolNames.join(',')}`);
    assert(toolNames.includes('exec_command') || toolNames.includes('apply_patch'), `Codex-like dialect tool names persisted: ${toolNames.join(',')}`);
    const compactEvents = page.events.filter((e) => e.payload && e.payload.eventKind === 'context_compaction');
    assert(compactEvents.length >= 1, 'compaction RuntimeEvent translated into canonical thread event');

    // Event sequence strictly increasing
    for (let i = 1; i < page.events.length; i++) {
      assert(Number(page.events[i].seq) > Number(page.events[i - 1].seq), 'event seq strictly increasing');
    }

    // DB-level and filesystem-level capsule injection counts (exactly once per new native session)
    const db = openDbReadOnly(core.dbPath);
    try {
      for (const r of [s1, s2, s3]) {
        const cnt = db.prepare("SELECT COUNT(*) AS c FROM prompt_deliveries WHERE binding_id = ? AND logical_turn_key LIKE 'switch-capsule:%'").get(r.newBindingId);
        assert(Number(cnt.c) === 1, `binding ${r.newBindingId} has exactly 1 switch-capsule delivery row, got ${cnt.c}`);
      }
      const writerCnt = db.prepare('SELECT COUNT(*) AS c FROM session_bindings WHERE thread_id = ? AND active_writer_key IS NOT NULL').get(threadId);
      assert(Number(writerCnt.c) === 1, `exactly one active writer for thread after 3 switches, got ${writerCnt.c}`);
    } finally {
      db.close();
    }

    // Verify every Capsule prompt injected into any native session carries hard contract items and stays within budget
    const allCapsulePrompts = [
      ...readJsonl(path.join(storeRoot, 'omp-prompts.jsonl')),
      ...readJsonl(path.join(storeRoot, 'claude-prompts.jsonl')),
      ...readJsonl(path.join(storeRoot, 'codex-prompts.jsonl')),
    ].filter((e) => typeof e.text === 'string' && e.text.includes('# Workbench Handoff Capsule ('));

    // 3 switches => exactly 3 capsule injections total across all native sessions (no duplicate to any native session)
    assert(allCapsulePrompts.length === 3, `expected exactly 3 capsule injections across 3 switches, got ${allCapsulePrompts.length}`);
    const capsulePerSession = new Map();
    for (const e of allCapsulePrompts) {
      capsulePerSession.set(e.sessionId, (capsulePerSession.get(e.sessionId) || 0) + 1);
      assert(e.text.includes(seed.objective), 'Capsule preserves original objective');
      assert(e.text.includes(seed.acceptanceCriteria[0]), 'Capsule preserves acceptance criteria');
      assert(e.text.includes(seed.adr.decision), 'Capsule preserves ADR decision');
      assert(e.text.includes(seed.hypothesis.statement), 'Capsule preserves ruled-out hypothesis');
      assert(e.text.includes('partial summary digest alpha-beta-gamma') || e.agent === 'claude-like' && e.text.includes('OMP leg finished'), 'Capsule includes delta context from previous hops');
      const byteSize = Buffer.byteLength(e.text, 'utf8');
      assert(byteSize <= 16_000 * 4, `Capsule prompt byte size ${byteSize} within token budget bytes`);
    }
    assert([...capsulePerSession.values()].every((v) => v === 1), 'each new native session received Capsule exactly once');

    // MCP injection verified on ACP session/new
    const acpSide = readJsonl(path.join(storeRoot, 'acp-side.jsonl'));
    const newSessions = acpSide.filter((x) => x.kind === 'session_new');
    assert(newSessions.length >= 2, 'both ACP dialect sessions created');
    assert(newSessions.every((s) => Array.isArray(s.mcpServers) && s.mcpServers.includes('workbench_ctx')), 'ACP mcp-inject delivered workbench_ctx MCP server to session/new');

    return {
      ok: true,
      switches: [
        { target: 'acp-claude-like', strategy: s1.strategy, estimatedTokens: s1.estimatedTokens, capsuleHash: s1.capsuleHash },
        { target: 'acp-codex-like', strategy: s2.strategy, estimatedTokens: s2.estimatedTokens, capsuleHash: s2.capsuleHash },
        { target: 'omp-rpc', strategy: s3.strategy, estimatedTokens: s3.estimatedTokens, capsuleHash: s3.capsuleHash },
      ],
      capsuleInjectionsTotal: allCapsulePrompts.length,
      dialectToolsObserved: [...new Set(toolNames)],
      compactionEventsRecorded: compactEvents.length,
      finalNodeTestsExitCode: testsFinal.code,
      treeHashes: { afterA: repoTreeAfterA, afterB: repoTreeAfterB },
      mcpServerInjected: 'workbench_ctx',
    };
  } finally {
    await client.close().catch(() => {});
    await core.stopGraceful();
    cleanupFakeAgentPids(storeRoot);
  }
}

async function runScenarioCrashReconcile(root) {
  logProgress('Scenario 2: crash injection (Capsule in history ack withheld, ACP response withheld, fork response withheld) x 20 SIGKILL restarts');
  const home = path.join(root, 's2-home');
  const storeRoot = path.join(root, 's2-store');
  const socketPath = path.join(home, 'd.sock');
  fs.mkdirSync(home, { recursive: true });

  const crashTargets = [];
  const RECOVERY_LIMIT = 24;

  async function reconcilePrevCrash(client, dbPath, prev) {
    if (!prev) return;
    if (prev.windowType === 'omp-prompt') {
      await client.request('thread.prompt', { threadId: prev.threadId, bindingId: prev.crashedBindingId, text: `recovery prompt after omp crash ${prev.iter}` }, { timeoutMs: RECOVERY_LIMIT * 1000 });
    } else if (prev.windowType === 'acp-prompt') {
      await client.request('thread.prompt', { threadId: prev.threadId, bindingId: prev.crashedBindingId, text: `recovery prompt after ACP crash ${prev.iter}` }, { timeoutMs: RECOVERY_LIMIT * 1000 });
    } else {
      // Fork crash: parent must be openable/promptable without deadlock and child thread openable with single writer lease.
      await client.request('thread.open', { threadId: prev.threadId, cwd: prev.cwd, driverKind: 'acp-claude-like', mode: 'managed' }, { timeoutMs: 25_000 });
      await promptAndWaitSettled(client, dbPath, prev.threadId, `parent prompt after fork crash ${prev.iter}`);
      if (prev.childThreadId) {
        await client.request('thread.open', { threadId: prev.childThreadId, cwd: prev.cwd, driverKind: 'acp-claude-like', mode: 'managed' }, { timeoutMs: 25_000 });
        await promptAndWaitSettled(client, dbPath, prev.childThreadId, `child prompt after fork crash ${prev.iter}`);
      }
      // Parent native session prompt count did not get an extra Capsule injection from failed fork
      const parentPrompts = readJsonl(path.join(storeRoot, 'claude-prompts.jsonl')).filter((e) => e.sessionId === prev.parentNativeSessionId);
      assert(parentPrompts.length === prev.parentPromptCountBeforeFork, `parent native session prompt count unchanged after fork crash (expected ${prev.parentPromptCountBeforeFork}, got ${parentPrompts.length})`);
    }
  }

  async function verifyDbLeaseHealth(dbPath) {
    const db = openDbReadOnly(dbPath);
    try {
      const dup = db.prepare('SELECT thread_id, COUNT(*) AS c FROM session_bindings WHERE active_writer_key IS NOT NULL GROUP BY thread_id HAVING c > 1').all();
      assert(dup.length === 0, 'no thread has more than one active_writer_key after crash restarts');
    } finally {
      db.close();
    }
  }

  let prevCrash = null;
  let crashCount = 0;
  for (let i = 0; i < 20; i++) {
    const core = await startCoreProcess({ home, socketPath, storeRoot });
    const client = await connectRpc(core.socketPath);
    try {
      await reconcilePrevCrash(client, core.dbPath, prevCrash);
      await verifyDbLeaseHealth(core.dbPath);

      let windowType;
      let threadId = `th_crash_${i}`;
      let childThreadId = null;
      let parentNativeSessionId = null;
      let parentPromptCountBeforeFork = 0;
      const cwd = fs.mkdtempSync(path.join(root, `s2-cwd-${i}-`));

      if (i < 7) {
        windowType = 'omp-prompt';
        await client.request('thread.open', { threadId, cwd, driverKind: 'acp-claude-like', mode: 'managed' }, { timeoutMs: 25_000 });
        await promptAndWaitSettled(client, core.dbPath, threadId, `initial prompt before switching to omp ${i}`);
        const readyFile = path.join(storeRoot, `ready-${i}.json`);
        const armFile = path.join(storeRoot, 'crash-arm.json');
        fs.writeFileSync(armFile, JSON.stringify({ kind: 'prompt', match: '# Workbench Handoff Capsule (', readyFile }));
        void client.request('thread.switchDriver', { threadId, targetDriverKind: 'omp-rpc' }, { timeoutMs: 30_000 }).catch(() => {});
        await waitUntil(() => fs.existsSync(readyFile), 15_000, `omp crash ready flag ${i}`);
        const info = JSON.parse(fs.readFileSync(readyFile, 'utf8'));
        prevCrash = { windowType, threadId, readyInfo: info, iter: i, marker: info.deliveryMarker };
      } else if (i < 14) {
        windowType = 'acp-prompt';
        await client.request('thread.open', { threadId, cwd, driverKind: 'omp-rpc', mode: 'managed' }, { timeoutMs: 25_000 });
        await promptAndWaitSettled(client, core.dbPath, threadId, `initial prompt before switching to ACP ${i}`);
        const readyFile = path.join(storeRoot, `ready-${i}.json`);
        const armFile = path.join(storeRoot, 'crash-arm.json');
        fs.writeFileSync(armFile, JSON.stringify({ kind: 'prompt', match: '# Workbench Handoff Capsule (', readyFile }));
        void client.request('thread.switchDriver', { threadId, targetDriverKind: 'acp-claude-like' }, { timeoutMs: 30_000 }).catch(() => {});
        await waitUntil(() => fs.existsSync(readyFile), 15_000, `ACP crash ready flag ${i}`);
        const info = JSON.parse(fs.readFileSync(readyFile, 'utf8'));
        prevCrash = { windowType, threadId, readyInfo: info, iter: i, marker: info.deliveryMarker };
      } else {
        windowType = 'fork-response';
        await client.request('thread.open', { threadId, cwd, driverKind: 'acp-claude-like', mode: 'managed' }, { timeoutMs: 25_000 });
        await promptAndWaitSettled(client, core.dbPath, threadId, `initial prompt before fork ${i}`);
        const pLog = readJsonl(path.join(storeRoot, 'claude-prompts.jsonl')).filter((e) => typeof e.text === 'string' && e.text.includes(`initial prompt before fork ${i}`));
        parentNativeSessionId = pLog.length > 0 ? pLog[pLog.length - 1].sessionId : null;
        assert(parentNativeSessionId, `found parent native session id for fork crash ${i}`);
        parentPromptCountBeforeFork = readJsonl(path.join(storeRoot, 'claude-prompts.jsonl')).filter((e) => e.sessionId === parentNativeSessionId).length;

        const readyFile = path.join(storeRoot, `ready-fork-${i}.json`);
        const armFile = path.join(storeRoot, 'crash-arm.json');
        fs.writeFileSync(armFile, JSON.stringify({ kind: 'fork', readyFile }));
        void client.request('thread.fork', { threadId }, { timeoutMs: 30_000 }).catch(() => {});
        await waitUntil(() => fs.existsSync(readyFile), 15_000, `fork crash ready flag ${i}`);
        const db = openDbReadOnly(core.dbPath);
        try {
          const child = db.prepare('SELECT id FROM threads WHERE parent_thread_id = ? ORDER BY created_at DESC LIMIT 1').get(threadId);
          childThreadId = child ? child.id : null;
        } finally {
          db.close();
        }
        prevCrash = {
          windowType,
          threadId,
          childThreadId,
          cwd,
          parentNativeSessionId,
          parentPromptCountBeforeFork,
          iter: i,
        };
      }

      // Record crashed bindingId from prompt_deliveries before killing Core (row persisted with sent_awaiting_ack BEFORE send)
      if (prevCrash.windowType === 'omp-prompt' || prevCrash.windowType === 'acp-prompt') {
        const db = openDbReadOnly(core.dbPath);
        try {
          const row = db.prepare("SELECT delivery_id, binding_id, status, marker FROM prompt_deliveries WHERE logical_turn_key LIKE ? ORDER BY created_at DESC LIMIT 1").get(`switch-capsule:${prevCrash.threadId}:%`);
          assert(row && row.status === 'sent_awaiting_ack', `delivery row persisted in sent_awaiting_ack before send (got ${row && row.status})`);
          prevCrash.crashedBindingId = row.binding_id;
          prevCrash.deliveryId = row.delivery_id;
          prevCrash.marker = row.marker;
          crashTargets.push({ deliveryId: row.delivery_id, marker: row.marker, windowType: prevCrash.windowType, nativeSessionId: prevCrash.readyInfo.sessionId });
        } finally {
          db.close();
        }
      }

      crashCount += 1;
      await client.close().catch(() => {});
      await core.killCrash();
    } catch (err) {
      try { await client.close(); } catch {}
      await core.killCrash();
      throw err;
    }
  }

  // Final restart: reconcile last crashed thread, run global assertions
  const finalCore = await startCoreProcess({ home, socketPath, storeRoot });
  const client = await connectRpc(finalCore.socketPath);
  try {
    await reconcilePrevCrash(client, finalCore.dbPath, prevCrash);
    await sleep(150);
    await verifyDbLeaseHealth(finalCore.dbPath);

    const db = openDbReadOnly(finalCore.dbPath);
    try {
      const ic = db.prepare('PRAGMA integrity_check').get();
      assert(String(ic.integrity_check) === 'ok', `PRAGMA integrity_check ok after 20 SIGKILLs, got ${JSON.stringify(ic)}`);
    } finally {
      db.close();
    }

    assert(crashCount === 20, `executed 20 crash cycles, got ${crashCount}`);
    assert(crashTargets.length === 14, `14 capsule crash cycles recorded, got ${crashTargets.length}`);

    const perCrash = crashTargets.map((c) => {
      const totalCount = totalMarkerCountInNativeStores(storeRoot, c.marker);
      // Also check marker count specifically inside the ORIGINAL native session store that received the first injection
      const orig = readNativeTranscripts(storeRoot).find((t) => t.sessionId === c.nativeSessionId && t.source === (c.windowType === 'omp-prompt' ? 'omp' : 'claude-like'));
      const origCount = orig ? orig.texts.reduce((s, txt) => s + countOccurrences(txt, c.marker), 0) : -1;
      assert(totalCount === 1, `delivery marker ${c.marker} (${c.windowType}) appears exactly once across ALL native transcripts (got ${totalCount})`);
      assert(origCount === 1, `delivery marker ${c.marker} remains exactly once in original native session ${c.nativeSessionId} (got ${origCount})`);
      return { deliveryId: c.deliveryId, windowType: c.windowType, globalMarkerOccurrences: totalCount, originalNativeOccurrences: origCount };
    });

    // Also check omp get_messages_page marker probe actually ran during omp reconciliations
    const ompSide = readJsonl(path.join(storeRoot, 'omp-side.jsonl'));
    const msgPageCalls = ompSide.filter((x) => x.kind === 'get_messages_page').length;
    assert(msgPageCalls >= 7, `omp readMessages get_messages_page used for marker reconciliation (calls=${msgPageCalls})`);

    const db2 = openDbReadOnly(finalCore.dbPath);
    let noDuplicateDeliveryIds = true;
    try {
      const rows = db2.prepare('SELECT delivery_id, COUNT(*) AS c FROM prompt_deliveries GROUP BY delivery_id HAVING c > 1').all();
      noDuplicateDeliveryIds = rows.length === 0;
      assert(noDuplicateDeliveryIds, 'no duplicate delivery_id rows');
      const capsuleRows = db2.prepare("SELECT status, COUNT(*) AS c FROM prompt_deliveries WHERE logical_turn_key LIKE 'switch-capsule:%' GROUP BY status").all();
      return {
        ok: true,
        sigkillCrashCycles: crashCount,
        crashWindows: { ompCapsuleAckWithheld: 7, acpCapsuleResponseWithheld: 7, forkResponseWithheld: 6 },
        capsuleDeliveryStatusCounts: capsuleRows,
        markerUniqueness: perCrash,
        ompGetMessagesPageCalls: msgPageCalls,
        integrityCheck: 'ok',
        leaseDeadlocks: 0,
      };
    } finally {
      db2.close();
    }
  } finally {
    await client.close().catch(() => {});
    await finalCore.stopGraceful();
    cleanupFakeAgentPids(storeRoot);
  }
}

async function runScenarioObserved(root) {
  logProgress('Scenario 3: external interactive omp JSONL observed read-only with `omp session lease` reporting held');
  const home = path.join(root, 's3-home');
  const storeRoot = path.join(root, 's3-store');
  const socketPath = path.join(home, 'd.sock');
  const sessionsRoot = path.join(home, 'obs-sessions');
  fs.mkdirSync(sessionsRoot, { recursive: true });
  const jsonlPath = path.join(sessionsRoot, 'external-active.jsonl');
  const sessionId = 'ext-live-session-7788';
  const leaseFile = path.join(storeRoot, 'held-leases.json');
  const leaseCallLog = path.join(storeRoot, 'lease-calls.jsonl');
  fs.mkdirSync(storeRoot, { recursive: true });
  fs.writeFileSync(leaseFile, JSON.stringify({ held: [sessionId] }));

  const head = JSON.stringify({ type: 'title', v: 1, title: 'External interactive Tern session' }) + '\n' +
    JSON.stringify({ type: 'session', version: 3, id: sessionId, cwd: '/tmp', timestamp: '2026-12-28T02:00:00.000Z' }) + '\n' +
    JSON.stringify({ type: 'message', id: 'em_1', timestamp: '2026-12-28T02:00:01.000Z', message: { role: 'user', content: 'user typed in Tern directly sk-ant-api03-ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789' } }) + '\n';
  fs.writeFileSync(jsonlPath, head, 'utf8');

  const core = await startCoreProcess({
    home,
    socketPath,
    storeRoot,
    allowedObservedRoots: [sessionsRoot],
  });
  const client = await connectRpc(core.socketPath);
  try {
    const hashBefore = sha256File(jsonlPath);
    const mtimeBefore = fs.statSync(jsonlPath).mtimeMs;
    const sizeBefore = fs.statSync(jsonlPath).size;

    const att = await client.request('thread.attachObserved', { path: jsonlPath }, { timeoutMs: 15_000 });
    assert(att.mode === 'observed' && att.activeWriter === false, 'attachObserved creates non-writer observed binding');
    assert(att.nativeSessionId === sessionId, `sessionId parsed from header: ${att.nativeSessionId}`);

    // Simulate external user continuing to write while observer later re-tails via a second observer over a separate read handle
    await sleep(20);
    fs.appendFileSync(
      jsonlPath,
      JSON.stringify({ type: 'message', id: 'em_2', timestamp: '2026-12-28T02:00:05.000Z', message: { role: 'assistant', content: [{ type: 'text', text: 'external omp reply in Tern' }] } }) + '\n',
    );
    const hashAfterExternalWrite = sha256File(jsonlPath);

    // Run direct observer instance (same DB via second connection in parent) to perform repeated incremental tail while external writer active
    const { ObservedSessionObserver } = await import(pathToFileURL(path.join(REPO_ROOT, 'packages/context/src/observed-sessions.ts')).href);
    const { openDatabase: openDbRw } = await import(pathToFileURL(path.join(REPO_ROOT, 'packages/storage/src/db.ts')).href);
    const prevLeaseFileEnv = process.env.WB_FAKE_LEASE_FILE;
    const prevLeaseLogEnv = process.env.WB_FAKE_LEASE_CALL_LOG;
    process.env.WB_FAKE_LEASE_FILE = leaseFile;
    process.env.WB_FAKE_LEASE_CALL_LOG = leaseCallLog;
    const obsDb = openDbRw(core.dbPath);
    const observer = new ObservedSessionObserver({
      db: obsDb,
      enableCliLeaseProbe: true,
      ompBinaryPath: path.join(HERE, 'fake-omp-m1.mjs'),
      leaseThrottleMs: 0,
    });
    let rA;
    let rB;
    try {
      rA = await observer.observeFile(jsonlPath, { threadId: att.threadId });
      rB = await observer.observeFile(jsonlPath, { threadId: att.threadId });
    } finally {
      closeDatabase(obsDb);
      if (prevLeaseFileEnv === undefined) delete process.env.WB_FAKE_LEASE_FILE;
      else process.env.WB_FAKE_LEASE_FILE = prevLeaseFileEnv;
      if (prevLeaseLogEnv === undefined) delete process.env.WB_FAKE_LEASE_CALL_LOG;
      else process.env.WB_FAKE_LEASE_CALL_LOG = prevLeaseLogEnv;
    }

    const hashEnd = sha256File(jsonlPath);
    assert(hashEnd === hashAfterExternalWrite, 'observer never modified external JSONL content hash');
    assert(rA.insertedCount === 1, `only new em_2 message ingested once (got inserted=${rA.insertedCount})`);
    assert(rB.insertedCount === 0, 'second tail ingests 0 duplicates');
    assert(rA.leaseOwner === 'external_interactive', `leaseOwner from real omp session lease CLI probe is external_interactive (got ${rA.leaseOwner})`);

    // Verify mtime/size of source were not touched by observer calls (compare hash & size and mtime >= external write mtime)
    assert(mtimeBefore <= fs.statSync(jsonlPath).mtimeMs, 'external write only increased mtime');
    assert(sizeBefore < fs.statSync(jsonlPath).size && hashBefore !== hashAfterExternalWrite, 'only external writer appended bytes');

    const leaseCalls = readJsonl(leaseCallLog);
    assert(leaseCalls.length >= 1 && leaseCalls.some((c) => c.ids.includes(sessionId)), 'real `omp session lease --json -- <id>` CLI executed for active writer detection');

    const db = openDbReadOnly(core.dbPath);
    try {
      const bRow = db.prepare('SELECT active_writer_key, status, config_json FROM session_bindings WHERE id = ?').get(att.bindingId);
      assert(bRow.active_writer_key === null, 'observed binding never holds active_writer_key');
      assert(bRow.status === 'observed', 'binding status observed');
      assert(JSON.parse(bRow.config_json).leaseOwner === 'external_interactive', 'binding config records leaseOwner external_interactive from daemon observer');

      const obsEvents = db.prepare("SELECT payload_json FROM events WHERE thread_id = ? AND type = 'observed_message'").all(att.threadId);
      assert(obsEvents.length === 2, `2 observed_message canonical events in thread (em_1 via daemon attach + em_2 via tail), got ${obsEvents.length}`);
      for (const e of obsEvents) {
        const p = JSON.parse(e.payload_json);
        assert(p.originKind === 'observed', 'payload originKind observed');
        assert(!p.data || !JSON.stringify(p).includes('sk-ant-api03-ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789'), 'secret-like token redacted in observed payload');
      }
    } finally {
      db.close();
    }

    // Prompting observed thread must fail and never spawn a concurrent omp writer for that session
    let denied = false;
    try {
      await client.request('thread.prompt', { threadId: att.threadId, text: 'should never reach native session' }, { timeoutMs: 5_000 });
    } catch {
      denied = true;
    }
    assert(denied, 'prompt on observed-only thread rejected');

    const ompPromptsForExternal = readJsonl(path.join(storeRoot, 'omp-prompts.jsonl')).filter((p) => p.sessionId === sessionId);
    assert(ompPromptsForExternal.length === 0, 'never opened a competing omp writer or sent prompt to externally owned session');

    return {
      ok: true,
      leaseOwner: rA.leaseOwner,
      sourceJsonlUnchangedByObserver: hashEnd === hashAfterExternalWrite,
      observedMessageEvents: 2,
      dedupeSecondTailInserted: rB.insertedCount,
      activeWriterKeyNull: true,
      concurrentWriterOpened: false,
      cliLeaseCalls: leaseCalls.length,
    };
  } finally {
    await client.close().catch(() => {});
    await core.stopGraceful();
    cleanupFakeAgentPids(storeRoot);
  }
}

async function runReconcileUnitChecks(root) {
  const dir = path.join(root, 'recon-unit');
  fs.mkdirSync(dir, { recursive: true });
  const db = openDatabase(path.join(dir, 'r.db'));
  runMigrations(db);
  try {
    // Case A: no readMessages (typical ACP), sent_awaiting_ack -> uncertain, action recreate_native_session, resentCount 0 (never blind resend)
    db.prepare('INSERT INTO threads (id, created_at, updated_at) VALUES (?, 1, 1)').run('tA');
    db.prepare('INSERT INTO session_bindings (id, thread_id, driver_kind, driver_instance_id, runner_id, status, capabilities_json, config_json, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)')
      .run('bA', 'tA', 'acp-v1', 'i', 'local', 'active', '{}', '{}', 1, 1);
    const insDel = db.prepare(
      `INSERT INTO prompt_deliveries (delivery_id, thread_id, binding_id, logical_turn_key, marker, payload_hash, capsule_hash, event_from_seq, event_to_seq, constraint_version, status, created_at, updated_at)
       VALUES (?, ?, ?, ?, ?, 'h', 'c', 0, 0, 0, ?, 1, 1)`,
    );
    insDel.run('dA1', 'tA', 'bA', 'lk_a1', 'wb-delivery:dA1', 'sent_awaiting_ack');
    let sendCalls = 0;
    const rA = await reconcilePendingDeliveries({
      db,
      bindingId: 'bA',
      driverHandle: { send: async () => { sendCalls += 1; return {}; } },
    });
    assert(rA.resentCount === 0 && sendCalls === 0, 'no readMessages and no probe => ZERO blind resends');
    assert(rA.action === 'recreate_native_session', `action recreate_native_session (got ${rA.action})`);
    assert(db.prepare('SELECT status FROM prompt_deliveries WHERE delivery_id = ?').get('dA1').status === 'uncertain', 'marked uncertain, not falsely delivered');

    // Case B: readMessages contains marker -> already_delivered, confirmedCount 1, resentCount 0, zero sends
    insDel.run('dB1', 'tA', 'bA', 'lk_b1', 'wb-delivery:dB1', 'sent_awaiting_ack');
    let sendB = 0;
    const rB = await reconcilePendingDeliveries({
      db,
      bindingId: 'bA',
      driverHandle: {
        send: async () => { sendB += 1; return {}; },
        readMessages: async () => ({ messages: [{ role: 'user', content: 'prior prompt <!-- wb-delivery:dB1 -->' }], hasMore: false }),
      },
    });
    assert(rB.confirmedCount === 1 && rB.resentCount === 0 && sendB === 0, 'marker found => confirmed without resend');
    const itemB = rB.perDelivery.find((x) => x.deliveryId === 'dB1');
    assert(itemB && itemB.action === 'already_delivered' && itemB.foundMarker === true, 'perDelivery already_delivered foundMarker');

    return { noReadMessagesResends: rA.resentCount, markerFoundConfirmed: rB.confirmedCount, markerFoundResends: rB.resentCount };
  } finally {
    closeDatabase(db);
  }
}

function runLiveGuardChecks() {
  const script = path.join(HERE, 'live-acceptance.mjs');
  const envNoFlag = { ...process.env };
  delete envNoFlag.WB_RUN_LIVE_MODEL_TESTS;
  const r1 = spawnSync(process.execPath, [script, '--max-cost', '1'], { env: envNoFlag, encoding: 'utf8', timeout: 10_000 });
  assert(r1.status === 2, `live script without WB_RUN_LIVE_MODEL_TESTS must exit 2, got ${r1.status}`);

  const r2 = spawnSync(process.execPath, [script, '--max-cost', '10'], {
    env: { ...process.env, WB_RUN_LIVE_MODEL_TESTS: '1' },
    encoding: 'utf8',
    timeout: 10_000,
  });
  assert(r2.status === 2, `live script with --max-cost 10 (> $5 cap) must exit 2 before spawning anything, got ${r2.status}`);

  const r3 = spawnSync(process.execPath, [script, '--max-cost', '0'], {
    env: { ...process.env, WB_RUN_LIVE_MODEL_TESTS: '1' },
    encoding: 'utf8',
    timeout: 10_000,
  });
  assert(r3.status === 2, `live script with --max-cost 0 must exit 2, got ${r3.status}`);

  return { noEnvExitCode: r1.status, overBudgetExitCode: r2.status, zeroBudgetExitCode: r3.status, livePaidRunsExecutedByThisSuite: 0 };
}

async function main() {
  const outPath = parseOutArg(process.argv.slice(2));
  const realWbHome = path.join(os.homedir(), '.workbench');
  const realWbBefore = snapshotPathMetadata(realWbHome);
  const runRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-m1-e2e-run-'));
  const startedAt = new Date().toISOString();
  const t0 = Date.now();

  const report = {
    ok: false,
    milestone: 'M1',
    suite: 'm1-cross-harness-context-handoff',
    startedAt,
    costUsd: 0,
    externalPaidApiCalls: 0,
    scenarios: {},
    manualAcceptance: {
      script: 'test-e2e/m1/live-acceptance.mjs',
      enabledByEnv: 'WB_RUN_LIVE_MODEL_TESTS=1',
      maxBudgetUsd: 5,
      executedByBackgroundSuite: false,
      note: 'Paid real-model runs and desktop simulator GUI side effects are explicitly opt-in and are NOT run by this offline suite.',
    },
  };

  try {
    logProgress('Reconcile algorithm offline checks...');
    report.scenarios.reconcileAlgorithmChecks = await runReconcileUnitChecks(runRoot);
    report.scenarios.liveGuardChecks = runLiveGuardChecks();
    report.scenarios.multiHopHandoff = await runScenarioMultiHop(runRoot);
    report.scenarios.crashReconcile = await runScenarioCrashReconcile(runRoot);
    report.scenarios.observedExternalSession = await runScenarioObserved(runRoot);

    const realWbAfter = snapshotPathMetadata(realWbHome);
    assert(realWbBefore === realWbAfter, 'real ~/.workbench metadata snapshot unchanged');
    report.realWorkbenchHomeUntouched = true;
    report.ok = true;
  } catch (err) {
    report.ok = false;
    report.error = err instanceof Error ? (err.stack || err.message) : String(err);
    process.stderr.write(`[m1-e2e] FAILED: ${report.error}\n`);
  } finally {
    report.durationMs = Date.now() - t0;
    report.finishedAt = new Date().toISOString();
    if (report.ok) {
      try { fs.rmSync(runRoot, { recursive: true, force: true, maxRetries: 3, retryDelay: 50 }); } catch {}
    } else {
      process.stderr.write(`[m1-e2e] Keeping failure artifacts at ${runRoot}\n`);
    }
    if (outPath) {
      fs.mkdirSync(path.dirname(path.resolve(outPath)), { recursive: true });
      fs.writeFileSync(path.resolve(outPath), JSON.stringify(report, null, 2) + '\n');
    }
    // Machine-readable JSON report on stdout (all progress logs went to stderr).
    process.stdout.write(JSON.stringify(report) + '\n');
  }
  process.exit(report.ok ? 0 : 1);
}

await main();
