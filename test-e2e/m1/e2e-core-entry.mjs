// M1 E2E daemon Core entry: real startDaemon + real OmpRpcDriver + real AcpV1Driver wired to scripted fake agents.
// Executed via: node --conditions=source --import tsx e2e-core-entry.mjs
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, '..', '..');
const tsImport = (rel) => pathToFileURL(path.join(REPO_ROOT, rel)).href;

const { startDaemon } = await import(tsImport('apps/workbenchd/src/composition.ts'));
const { OmpRpcDriver } = await import(tsImport('packages/runtime-omp/src/driver.ts'));
const { AcpV1Driver } = await import(tsImport('packages/runtime-acp/src/driver.ts'));
const { ContextStore } = await import(tsImport('packages/context/src/store.ts'));
const { ContextRecordsRepo } = await import(tsImport('packages/context/src/records-repo.ts'));

const home = process.env.WORKBENCH_HOME;
const storeRoot = process.env.WB_M1_FAKE_STORE_ROOT;
const ompStoreDir = path.join(storeRoot, 'omp-native');
const acpStoreDir = path.join(storeRoot, 'acp-native');
for (const d of [home, storeRoot, ompStoreDir, acpStoreDir, path.join(home, 'omp-overlay'), path.join(home, 'omp-sessions')]) fs.mkdirSync(d, { recursive: true });

const fakeOmpPath = path.join(HERE, 'fake-omp-m1.mjs');
const fakeClaudePath = path.join(HERE, 'fake-acp-claude.mjs');
const fakeCodexPath = path.join(HERE, 'fake-acp-codex.mjs');
const crashArmFile = path.join(storeRoot, 'crash-arm.json');

const ompPromptLog = path.join(storeRoot, 'omp-prompts.jsonl');
const claudePromptLog = path.join(storeRoot, 'claude-prompts.jsonl');
const codexPromptLog = path.join(storeRoot, 'codex-prompts.jsonl');

const ompDriverForBinding = {
  kind: 'omp-rpc',
  async probe() {
    return { ok: true, status: 'healthy', checkedAt: Date.now() };
  },
  async open(spec, ctx) {
    const bridge = ctx.hostToolBridge ?? spec.hostToolBridge;
    const d = new OmpRpcDriver({
      binaryPath: fakeOmpPath,
      stateDir: path.join(home, 'omp-overlay'),
      sessionDir: path.join(home, 'omp-sessions'),
      ephemeralSession: false,
      skipLeaseCheck: true,
      closeGraceMs: 800,
      interruptTimeoutMs: 2_000,
      ...(bridge ? { bridge } : {}),
      env: {
        PATH: process.env.PATH || '/usr/bin:/bin',
        HOME: home,
        TMPDIR: process.env.TMPDIR || '/tmp',
        WB_FAKE_OMP_STORE_DIR: ompStoreDir,
        WB_FAKE_AGENT_PROMPT_LOG: ompPromptLog,
        WB_FAKE_CRASH_ARM_FILE: crashArmFile,
        WB_FAKE_OMP_SIDE_LOG: path.join(storeRoot, 'omp-side.jsonl'),
        WB_FAKE_LEASE_FILE: path.join(storeRoot, 'held-leases.json'),
        WB_FAKE_LEASE_CALL_LOG: path.join(storeRoot, 'lease-calls.jsonl'),
      },
    });
    return d.open(spec, ctx);
  },
};

const cleanBaseEnv = {
  PATH: process.env.PATH || '/usr/bin:/bin',
  TMPDIR: process.env.TMPDIR || '/tmp',
  HOME: home,
  FAKE_ACP_STATE_DIR: acpStoreDir,
  FAKE_ACP_CRASH_ARM_FILE: crashArmFile,
  FAKE_ACP_SIDE_LOG: path.join(storeRoot, 'acp-side.jsonl'),
};

const acpClaudeDriver = new AcpV1Driver({
  program: process.execPath,
  args: [fakeClaudePath],
  env: { ...cleanBaseEnv, FAKE_ACP_PROMPT_LOG: claudePromptLog },
  autoApprovePermissions: true,
  closeGraceMs: 800,
  initializeTimeoutMs: 10_000,
  openTimeoutMs: 20_000,
});

const acpCodexDriver = new AcpV1Driver({
  program: process.execPath,
  args: [fakeCodexPath],
  env: { ...cleanBaseEnv, FAKE_ACP_PROMPT_LOG: codexPromptLog },
  autoApprovePermissions: true,
  closeGraceMs: 800,
  initializeTimeoutMs: 10_000,
  openTimeoutMs: 20_000,
});

const rt = await startDaemon({
  workbenchHome: home,
  ...(process.env.WB_M1_SOCKET_PATH ? { socketPath: process.env.WB_M1_SOCKET_PATH } : {}),
  ompBinaryPath: fakeOmpPath,
  autoApprovePermissions: true,
  ...(process.env.WB_M1_ALLOWED_OBSERVED_ROOTS ? { allowedObservedRoots: JSON.parse(process.env.WB_M1_ALLOWED_OBSERVED_ROOTS) } : {}),
  sessionServiceDrivers: {
    'omp-rpc': ompDriverForBinding,
    'acp-claude-like': acpClaudeDriver,
    'acp-codex-like': acpCodexDriver,
    'acp-v1': acpClaudeDriver,
  },
});

if (process.env.WB_M1_SEED_JSON) {
  const seed = JSON.parse(process.env.WB_M1_SEED_JSON);
  const metaKey = `m1_seed_done:${seed.threadId}`;
  const done = rt.db.prepare('SELECT value_json FROM meta WHERE key = ?').get(metaKey);
  if (!done) {
    const now = Date.now();
    rt.db.prepare(
      `INSERT INTO tasks (id, title, objective, status, autonomy_profile, budget_json, spec_json, created_at, updated_at)
       VALUES (?, ?, ?, 'running', 'A2', '{}', ?, ?, ?)
       ON CONFLICT(id) DO UPDATE SET spec_json = excluded.spec_json, title = excluded.title`,
    ).run(seed.taskId, seed.objective.slice(0, 40), seed.objective, JSON.stringify({ objective: seed.objective, acceptanceCriteria: seed.acceptanceCriteria }), now, now);
    rt.db.prepare('INSERT OR IGNORE INTO threads (id, task_id, title, created_at, updated_at) VALUES (?, ?, ?, ?, ?)').run(seed.threadId, seed.taskId, seed.objective.slice(0, 40), now, now);
    rt.db.prepare('UPDATE threads SET task_id = ? WHERE id = ?').run(seed.taskId, seed.threadId);

    const cs = new ContextStore(rt.db);
    const rr = new ContextRecordsRepo(rt.db);
    cs.putBlock({
      threadId: seed.threadId,
      kind: 'objective',
      content: seed.objective,
      provenance: { authorKind: 'workbench_policy', threadId: seed.threadId },
      callerChannel: 'internal',
    });
    rr.createAdr({
      id: `adr_${seed.threadId}`,
      threadId: seed.threadId,
      title: seed.adr.title,
      decision: seed.adr.decision,
      rationale: seed.adr.rationale,
      status: 'accepted',
      provenance: { authorKind: 'workbench_policy', threadId: seed.threadId },
    });
    rr.createHypothesis({
      id: `hyp_${seed.threadId}`,
      threadId: seed.threadId,
      statement: seed.hypothesis.statement,
      status: 'open',
      provenance: { authorKind: 'workbench_policy', threadId: seed.threadId },
    });
    rr.updateHypothesisStatus(`hyp_${seed.threadId}`, 'ruled_out', seed.hypothesis.whyRuledOut);
    rt.db.prepare('INSERT INTO meta (key, value_json) VALUES (?, ?)').run(metaKey, JSON.stringify({ ok: true }));
  }
}

let stopping = false;
async function shutdown(code) {
  if (stopping) return;
  stopping = true;
  try { await rt.stop({ graceMs: 3_000 }); } catch {}
  process.exit(code);
}
process.on('SIGTERM', () => void shutdown(0));
process.on('SIGINT', () => void shutdown(0));

process.stdout.write(JSON.stringify({ ready: true, socketPath: rt.socketPath, dbPath: rt.config.dbPath, pid: process.pid }) + '\n');
