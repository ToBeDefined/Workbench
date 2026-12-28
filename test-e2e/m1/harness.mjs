import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn, spawnSync } from 'node:child_process';
import { DatabaseSync } from 'node:sqlite';
import { fileURLToPath, pathToFileURL } from 'node:url';

export const HERE = path.dirname(fileURLToPath(import.meta.url));
export const REPO_ROOT = path.resolve(HERE, '..', '..');
export const CORE_ENTRY = path.join(HERE, 'e2e-core-entry.mjs');

export function sleep(ms) {
  return new Promise((r) => setTimeout(r, ms));
}

export function tsxLoaderUrl() {
  return import.meta.resolve('tsx');
}

export async function waitUntil(pred, timeoutMs = 15_000, label = 'condition') {
  const t0 = Date.now();
  for (;;) {
    const ok = await pred();
    if (ok) return;
    if (Date.now() - t0 > timeoutMs) throw new Error(`waitUntil timeout (${timeoutMs}ms): ${label}`);
    await sleep(30);
  }
}

export function makeCleanEnv(home, extra = {}) {
  return {
    PATH: process.env.PATH || '/usr/bin:/bin:/usr/local/bin:/opt/homebrew/bin',
    LANG: 'C.UTF-8',
    LC_ALL: 'C.UTF-8',
    TMPDIR: process.env.TMPDIR || '/tmp',
    HOME: path.join(home, 'git-home'),
    WORKBENCH_HOME: home,
    GIT_CONFIG_NOSYSTEM: '1',
    GIT_TERMINAL_PROMPT: '0',
    GIT_PAGER: 'cat',
    ...extra,
  };
}

function isPidAlive(pid) {
  try { process.kill(pid, 0); return true; } catch (e) { return Boolean(e && e.code === 'EPERM'); }
}

export function collectFakePidsFromLogs(storeRoot) {
  const pids = new Set();
  const files = [
    'omp-prompts.jsonl',
    'omp-side.jsonl',
    'claude-prompts.jsonl',
    'codex-prompts.jsonl',
    'acp-side.jsonl',
  ];
  for (const f of files) {
    const fp = path.join(storeRoot, f);
    if (!fs.existsSync(fp)) continue;
    try {
      for (const line of fs.readFileSync(fp, 'utf8').split('\n')) {
        if (!line.trim()) continue;
        const obj = JSON.parse(line);
        if (Number.isInteger(obj.pid) && obj.pid > 0) pids.add(obj.pid);
      }
    } catch {}
  }
  return [...pids];
}

export function cleanupFakeAgentPids(storeRoot) {
  for (const pid of collectFakePidsFromLogs(storeRoot)) {
    if (pid === process.pid) continue;
    try { if (isPidAlive(pid)) process.kill(pid, 'SIGKILL'); } catch {}
  }
}

export async function startCoreProcess({ home, socketPath, storeRoot, seedJson, allowedObservedRoots, extraEnv = {} }) {
  fs.mkdirSync(path.join(home, 'git-home'), { recursive: true });
  const env = makeCleanEnv(home, {
    WB_M1_SOCKET_PATH: socketPath,
    WB_M1_FAKE_STORE_ROOT: storeRoot,
    WB_FAKE_LEASE_FILE: path.join(storeRoot, 'held-leases.json'),
    WB_FAKE_LEASE_CALL_LOG: path.join(storeRoot, 'lease-calls.jsonl'),
    ...(seedJson ? { WB_M1_SEED_JSON: typeof seedJson === 'string' ? seedJson : JSON.stringify(seedJson) } : {}),
    ...(allowedObservedRoots ? { WB_M1_ALLOWED_OBSERVED_ROOTS: JSON.stringify(allowedObservedRoots) } : {}),
    ...extraEnv,
  });

  const child = spawn(
    process.execPath,
    ['--conditions=source', '--import', fileURLToPath(tsxLoaderUrl()), CORE_ENTRY],
    { env, stdio: ['ignore', 'pipe', 'pipe'], detached: true },
  );

  let stderrTail = '';
  child.stderr?.on('data', (d) => { stderrTail = (stderrTail + String(d)).slice(-8_000); });
  child.stdout?.on('data', () => {});

  let ready = null;
  await new Promise((resolve, reject) => {
    let buf = '';
    const timer = setTimeout(() => reject(new Error(`Core ready timeout: ${stderrTail}`)), 30_000);
    const onData = (d) => {
      buf += String(d);
      const idx = buf.indexOf('\n');
      if (idx < 0) return;
      const line = buf.slice(0, idx);
      try {
        const obj = JSON.parse(line);
        if (obj && obj.ready) {
          clearTimeout(timer);
          ready = obj;
          child.stdout?.off('data', onData);
          resolve();
        }
      } catch {}
    };
    child.stdout?.on('data', onData);
    child.once('exit', (code, sig) => {
      clearTimeout(timer);
      reject(new Error(`Core exited before ready (${code}/${sig}): ${stderrTail}`));
    });
  });

  let exited = false;
  child.once('exit', () => { exited = true; });

  const handle = {
    child,
    pid: child.pid,
    socketPath: ready.socketPath,
    dbPath: ready.dbPath,
    getStderrTail: () => stderrTail,
    async killCrash() {
      try { child.kill('SIGKILL'); } catch {}
      try { process.kill(-child.pid, 'SIGKILL'); } catch {}
      await Promise.race([
        new Promise((r) => child.once('exit', r)),
        sleep(5_000),
      ]);
      await sleep(100);
      cleanupFakeAgentPids(storeRoot);
    },
    async stopGraceful() {
      if (exited || child.exitCode !== null || child.signalCode !== null) return;
      const done = new Promise((r) => child.once('exit', r));
      try { child.kill('SIGTERM'); } catch {}
      const r = await Promise.race([done.then(() => 'exited'), sleep(10_000).then(() => 'timeout')]);
      if (r === 'timeout') {
        try { child.kill('SIGKILL'); } catch {}
        try { process.kill(-child.pid, 'SIGKILL'); } catch {}
      }
      cleanupFakeAgentPids(storeRoot);
    },
  };
  return handle;
}

export async function connectRpc(socketPath) {
  const mod = await import(pathToFileURL(path.join(REPO_ROOT, 'packages/protocol/src/uds-client.ts')).href);
  const c = new mod.UdsClient({ socketPath, requestTimeoutMs: 25_000 });
  await c.connect(8_000);
  return c;
}

export function openDbReadOnly(dbPath) {
  return new DatabaseSync(dbPath, { readOnly: true });
}

export function queryEventsRpc(client, threadId, afterSeq = 0, limit = 500) {
  return client.request('context.events', { threadId, afterSeq, limit });
}

export function threadIdleSnapshot(dbPath, threadId) {
  const db = openDbReadOnly(dbPath);
  try {
    const lastTurnStart = Number(db.prepare("SELECT COALESCE(MAX(seq),0) AS m FROM events WHERE thread_id = ? AND type = 'turn_started'").get(threadId).m);
    const lastSettled = Number(db.prepare("SELECT COALESCE(MAX(seq),0) AS m FROM events WHERE thread_id = ? AND type = 'session_settled'").get(threadId).m);
    const lastTurnComp = Number(db.prepare("SELECT COALESCE(MAX(seq),0) AS m FROM events WHERE thread_id = ? AND type = 'turn_completed'").get(threadId).m);
    const pending = Number(db.prepare("SELECT COUNT(*) AS c FROM prompt_deliveries WHERE thread_id = ? AND status IN ('prepared','sent_awaiting_ack')").get(threadId).c);
    const wr = db.prepare('SELECT status FROM session_bindings WHERE thread_id = ? AND active_writer_key IS NOT NULL LIMIT 1').get(threadId);
    return { lastTurnStart, lastSettled, lastTurnComp, pending, bindingStatus: wr ? String(wr.status) : null };
  } finally {
    db.close();
  }
}

export async function waitThreadIdle(dbPath, threadId, timeoutMs = 25_000) {
  const t0 = Date.now();
  let stableCount = 0;
  for (;;) {
    const s = threadIdleSnapshot(dbPath, threadId);
    const ok =
      s.pending === 0 &&
      s.lastTurnStart <= s.lastSettled &&
      s.lastTurnStart <= s.lastTurnComp &&
      s.bindingStatus !== 'running';
    if (ok) {
      stableCount += 1;
      if (stableCount >= 2) {
        await sleep(60);
        const s2 = threadIdleSnapshot(dbPath, threadId);
        if (s2.pending === 0 && s2.lastTurnStart <= s2.lastSettled && s2.lastTurnStart <= s2.lastTurnComp && s2.bindingStatus !== 'running') return;
      }
    } else {
      stableCount = 0;
    }
    if (Date.now() - t0 > timeoutMs) throw new Error(`waitThreadIdle timeout on ${threadId}: ${JSON.stringify(threadIdleSnapshot(dbPath, threadId))}`);
    await sleep(45);
  }
}

export async function promptAndWaitSettled(client, dbPathOrThreadId, threadIdOrText, textOrOpts, maybeOpts) {
  // Overloads: (client, threadId, text, optsWithoutDb) legacy OR (client, dbPath, threadId, text, opts)
  let dbPath, threadId, text, opts;
  if (typeof textOrOpts === 'string') {
    dbPath = dbPathOrThreadId;
    threadId = threadIdOrText;
    text = textOrOpts;
    opts = maybeOpts || {};
  } else {
    throw new Error('promptAndWaitSettled requires (client, dbPath, threadId, text, opts)');
  }
  await waitThreadIdle(dbPath, threadId, opts.timeoutMs ?? 25_000);
  const before = threadIdleSnapshot(dbPath, threadId);
  const p = await client.request('thread.prompt', { threadId, text, ...(opts.bindingId ? { bindingId: opts.bindingId } : {}) }, { timeoutMs: 30_000 });
  if (p.status !== 'sent') {
    throw new Error(`thread.prompt did not reach sent status: ${JSON.stringify(p)}`);
  }
  await waitThreadIdle(dbPath, threadId, opts.timeoutMs ?? 25_000);
  if (p.deliveryId) {
    await waitUntil(() => {
      const db = openDbReadOnly(dbPath);
      try {
        const r = db.prepare('SELECT status FROM prompt_deliveries WHERE delivery_id = ?').get(p.deliveryId);
        return r && r.status === 'delivered';
      } finally { db.close(); }
    }, opts.timeoutMs ?? 25_000, `delivery ${p.deliveryId} delivered`);
  }
  void before;
  return p;
}

export async function switchAndWaitCapsuleSettled(client, dbPath, params) {
  await waitThreadIdle(dbPath, params.threadId);
  const sw = await client.request('thread.switchDriver', params, { timeoutMs: 45_000 });
  if (!sw || sw.ok !== true) throw new Error(`switchDriver failed: ${JSON.stringify(sw)}`);
  await waitThreadIdle(dbPath, params.threadId, 30_000);
  if (sw.deliveryId) {
    await waitUntil(() => {
      const db = openDbReadOnly(dbPath);
      try {
        const r = db.prepare('SELECT status FROM prompt_deliveries WHERE delivery_id = ?').get(sw.deliveryId);
        return r && r.status === 'delivered';
      } finally { db.close(); }
    }, 25_000, `switch capsule delivery ${sw.deliveryId} delivered`);
  }
  await sleep(60);
  await waitThreadIdle(dbPath, params.threadId, 25_000);
  return sw;
}

export function readJsonl(filePath) {
  if (!fs.existsSync(filePath)) return [];
  return fs.readFileSync(filePath, 'utf8').split('\n').filter(Boolean).map((l) => {
    try { return JSON.parse(l); } catch { return null; }
  }).filter(Boolean);
}

export function readNativeTranscripts(storeRoot) {
  const out = [];
  const ompDir = path.join(storeRoot, 'omp-native');
  const acpDir = path.join(storeRoot, 'acp-native');
  if (fs.existsSync(ompDir)) {
    for (const f of fs.readdirSync(ompDir).filter((n) => n.endsWith('.json'))) {
      const d = JSON.parse(fs.readFileSync(path.join(ompDir, f), 'utf8'));
      out.push({
        source: 'omp',
        sessionId: d.sessionId,
        nativeKey: path.join(ompDir, f),
        texts: (d.messages || []).map((m) => (typeof m.content === 'string' ? m.content : JSON.stringify(m.content))),
        raw: JSON.stringify(d),
      });
    }
  }
  if (fs.existsSync(acpDir)) {
    for (const f of fs.readdirSync(acpDir).filter((n) => n.endsWith('.json'))) {
      const d = JSON.parse(fs.readFileSync(path.join(acpDir, f), 'utf8'));
      out.push({
        source: d.dialect,
        sessionId: d.sessionId,
        nativeKey: path.join(acpDir, f),
        texts: (d.history || []).map((m) => m.text),
        raw: JSON.stringify(d),
      });
    }
  }
  return out;
}

export function countOccurrences(haystack, needle) {
  if (!needle) return 0;
  let count = 0;
  let idx = 0;
  for (;;) {
    idx = haystack.indexOf(needle, idx);
    if (idx < 0) return count;
    count += 1;
    idx += needle.length;
  }
}

export function runFixtureTests(cwd) {
  const r = spawnSync(process.execPath, ['--test'], { cwd, encoding: 'utf8', timeout: 20_000 });
  return { code: r.status, stdout: r.stdout || '', stderr: r.stderr || '' };
}

export function snapshotMeta(p) {
  try {
    const st = fs.statSync(p);
    return `${st.mtimeMs}:${st.size}`;
  } catch {
    return 'missing';
  }
}

export { os };
