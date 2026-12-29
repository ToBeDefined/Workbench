import fs from 'node:fs';
import path from 'node:path';
import net from 'node:net';
import crypto from 'node:crypto';
import { startDaemon } from '../../apps/workbenchd/dist/composition.js';
import { createLocalOwnerCallerScope } from '../../packages/contracts/dist/policy.js';
import { placeRunner } from '../../packages/runner-remote/dist/placement/policy.js';
import { assertWriteAllowed } from '../../packages/runner-remote/dist/distributed-leases/fence-enforcer.js';

const args = process.argv.slice(2);
function flagValue(name, fallback) {
  const i = args.indexOf(name);
  return i >= 0 && args[i + 1] ? args[i + 1] : fallback;
}

const home = path.resolve(flagValue('--home'));
const infoFile = path.resolve(flagValue('--info'));
const socketPath = path.join(home, 'd.sock');
const ctlSocketPath = path.join(home, 'ctl.sock');

fs.mkdirSync(home, { recursive: true, mode: 0o700 });

const rt = await startDaemon({
  workbenchHome: home,
  socketPath,
  remote: {
    enabled: true,
    wssEnabled: true,
    bindHost: '127.0.0.1',
    port: 0,
    wssPort: 0,
    allowInsecureLoopbackCookie: false,
  },
});

const db = rt.db;
const sub = rt.remoteSubsystem;
const gatesService = rt.m2Services.gatesService;
const attempts = new Map();
let inboxCursor = 0;

const attemptSyncTimer = setInterval(() => {
  const items = sub.runnerBridge.inbox();
  for (let i = inboxCursor; i < items.length; i += 1) {
    const it = items[i];
    if (it.frame?.type === 'session.event') {
      const ev = it.frame.event;
      const bId = ev?.bindingId;
      if (ev?.type === 'turn_completed' && bId && attempts.has(bId)) {
        const a = attempts.get(bId);
        if (a.state === 'running') a.state = 'completed';
      }
    }
  }
  inboxCursor = items.length;
}, 50);
attemptSyncTimer.unref();

function dedupedRunners() {
  const map = new Map();
  for (const r of sub.runnerBridge.listRunners()) map.set(r.runnerId, r);
  return Array.from(map.values());
}

const handlers = {
  ping: () => ({ ok: true, pid: process.pid }),
  info: () => ({
    webPort: sub.webHandle.port,
    publicOrigin: sub.webHandle.publicOrigin,
    wssPort: sub.wssHandle.port,
    socketPath: rt.socketPath,
    pid: process.pid,
  }),
  'runners.list': () => ({ runners: dedupedRunners() }),
  'runners.send': ({ runnerId, frame }) => {
    const entry = dedupedRunners().find((r) => r.runnerId === runnerId);
    if (!entry) return { ok: false, error: 'runner_not_connected' };
    return { ok: sub.wssHandle.sendToConnection(entry.connectionId, frame) !== false };
  },
  'runners.pendingGates': () => ({ gates: sub.runnerBridge.pendingGates() }),
  'runners.inbox': ({ afterIndex = 0 } = {}) => {
    const all = sub.runnerBridge.inbox();
    return { total: all.length, items: all.slice(afterIndex) };
  },
  place: ({ requirement }) => placeRunner({
    requirement,
    runners: sub.runnerRegistry.listRunners().map((r) => ({
      runnerId: r.runnerId, status: r.status, labels: r.labels, activeSlots: r.activeSlots, maxConcurrentJobs: r.maxConcurrentJobs,
    })),
  }),
  'registry.list': () => ({ runners: sub.runnerRegistry.listRunners() }),
  'registry.setStatus': ({ runnerId, status }) => ({ ok: sub.runnerRegistry.setStatus(runnerId, status) }),
  'registry.expire': ({ now, ttlMs }) => ({ expired: sub.runnerRegistry.expireStaleRunners(now, ttlMs) }),

  'lease.acquire': (p) => sub.leaseBroker.acquire(p),
  'lease.release': (p) => sub.leaseBroker.release(p),
  'lease.get': ({ resourceKey }) => ({ lease: sub.leaseBroker.get(resourceKey) ?? null }),
  'fence.check': ({ resourceKey, presentedToken, holderPrincipal, holderGeneration }) => {
    const lease = sub.leaseBroker.get(resourceKey);
    const res = assertWriteAllowed({ lease, presentedToken, holderPrincipal, holderGeneration, now: Date.now() });
    try {
      if (!res.ok) {
        sub.auditLogger.record({
          action: 'fence.write_denied',
          outcome: 'deny',
          riskClass: 'high',
          detail: { code: res.code, presentedToken, leaseToken: lease?.fencingToken ?? null, holderPrincipal },
        }, db);
      } else {
        sub.auditLogger.record({
          action: 'fence.write_allowed',
          outcome: 'allow',
          riskClass: 'low',
          detail: { token: presentedToken, holderPrincipal },
        }, db);
      }
    } catch { /* ignore audit error */ }
    return res;
  },

  'attempts.register': ({ bindingId, runnerId, label }) => {
    attempts.set(bindingId, { bindingId, runnerId, label, state: 'running', registeredAt: Date.now() });
    return { ok: true };
  },
  'attempts.list': () => ({ attempts: Array.from(attempts.values()).map((a) => ({ ...a })) }),

  'quarantine.runner': ({ runnerId, reason }) => {
    const q = sub.quarantine.quarantine(runnerId, reason);
    const interrupted = [];
    for (const a of attempts.values()) {
      if (a.runnerId === runnerId && a.state === 'running') {
        a.state = 'interrupted_unknown';
        interrupted.push(a.bindingId);
      }
    }
    try {
      sub.auditLogger.record({
        action: 'runner.quarantine',
        outcome: 'deny',
        riskClass: 'high',
        targetKind: 'runner',
        targetId: runnerId,
        detail: { reason, interruptedCount: interrupted.length },
      }, db);
    } catch { /* ignore */ }
    return { status: q.status, state: sub.quarantine.getState(runnerId), interrupted };
  },
  'quarantine.snapshot': () => ({
    states: Array.from(dedupedRunners().map((r) => r.runnerId)).map((id) => ({ runnerId: id, state: sub.quarantine.getState(id) })),
    interruptedUnknown: sub.quarantine.interruptedUnknown,
    canAssign: Object.fromEntries(dedupedRunners().map((r) => [r.runnerId, sub.quarantine.canAssignNewWork(r.runnerId)])),
  }),
  reconcile: ({ runnerId }) => {
    sub.runnerRegistry.setStatus(runnerId, 'reconciling');
    try {
      sub.quarantine.reconcile(runnerId);
      sub.quarantine.completeReconcile(runnerId);
      sub.runnerRegistry.setStatus(runnerId, 'online');
      return { ok: true, status: sub.runnerRegistry.get(runnerId)?.status ?? 'online' };
    } catch (err) {
      sub.runnerRegistry.setStatus(runnerId, 'offline');
      throw err;
    }
  },

  'gates.open': ({ title, choices }) => {
    const g = gatesService.openGateSync({
      title,
      kind: 'approval',
      gateKey: `e2e-${crypto.randomUUID()}`,
      workUnitKey: '',
      choices: choices ?? ['approve', 'reject'],
      riskClass: 'low',
    });
    return { id: g.id, status: g.status };
  },
  'gates.get': ({ id }) => {
    const g = gatesService.getGateSync(id);
    return { gate: g ? { id: g.id, status: g.status, resolution: g.resolution } : null };
  },
  'router.call': async ({ method, params }) => {
    const result = await rt.router.call(method, params ?? {}, { callerScope: createLocalOwnerCallerScope() });
    return { result };
  },

  'session.create': ({ accountId, scopes }) => {
    const now = Date.now();
    const principalId = `prn-${crypto.randomUUID().slice(0, 12)}`;
    db.prepare("INSERT INTO principals (id, account_id, kind, display_name, scopes_json, authz_version, created_at) VALUES (?, ?, 'human', ?, ?, 1, ?)")
      .run(principalId, accountId, principalId, JSON.stringify(scopes), now);
    const sessionToken = crypto.randomBytes(32).toString('base64url');
    const csrfToken = crypto.randomBytes(32).toString('base64url');
    const hash = (s) => crypto.createHash('sha256').update(s).digest('hex');
    const sessionId = `sess-${crypto.randomUUID().slice(0, 12)}`;
    db.prepare(`
      INSERT INTO remote_sessions (id, principal_id, account_id, token_hash, csrf_secret_hash, cnf_jkt, auth_method, authz_version, scopes_json, auth_time, expires_at, idle_expires_at, last_seen_at, revoked_at, created_at)
      VALUES (?, ?, ?, ?, ?, NULL, 'pair-invite', 1, ?, ?, ?, ?, ?, NULL, ?)
    `).run(sessionId, principalId, accountId, hash(sessionToken), hash(csrfToken), JSON.stringify(scopes), now, now + 3600_000, now + 1800_000, now, now);
    return {
      sessionId,
      principalId,
      accountId,
      sessionToken,
      csrfToken,
      cookie: `${sub.webHandle.cookieName}=${sessionToken}`,
      scopes,
    };
  },
  'session.bindCnfJkt': ({ sessionId, jkt }) => {
    db.prepare('UPDATE remote_sessions SET cnf_jkt = ? WHERE id = ?').run(jkt, sessionId);
    return { ok: true };
  },
  'session.revoke': ({ sessionId }) => {
    db.prepare('UPDATE remote_sessions SET revoked_at = ? WHERE id = ?').run(Date.now(), sessionId);
    return { ok: true };
  },
  'principal.tightenAuthz': ({ principalId }) => {
    db.prepare('UPDATE principals SET authz_version = authz_version + 1 WHERE id = ?').run(principalId);
    return { ok: true };
  },
  'owners.set': ({ kind, resourceId, accountId }) => {
    db.prepare(`
      INSERT INTO remote_resource_owners (resource_kind, resource_id, owner_account_id, created_at)
      VALUES (?, ?, ?, ?)
      ON CONFLICT(resource_kind, resource_id) DO UPDATE SET owner_account_id = excluded.owner_account_id
    `).run(kind, resourceId, accountId, Date.now());
    return { ok: true };
  },
  counts: ({ table }) => {
    const allowed = new Set(['remote_sessions', 'dpop_replay_proofs', 'ws_tickets', 'principals', 'gates', 'remote_audit_log']);
    if (!allowed.has(table)) throw new Error(`table not allowed: ${table}`);
    return { count: Number(db.prepare(`SELECT COUNT(*) AS c FROM ${table}`).get().c) };
  },
  auditSummary: () => {
    const rows = db.prepare('SELECT id, action, outcome, risk_class, detail_json FROM remote_audit_log ORDER BY id').all();
    return { rows, detailText: rows.map((r) => r.detail_json).join('\n') };
  },
  pingPort: () => ({ ok: true }),
};

const ctlServer = net.createServer((sock) => {
  let buf = '';
  sock.on('data', (chunk) => {
    buf += chunk.toString('utf8');
    let nl;
    while ((nl = buf.indexOf('\n')) >= 0) {
      const line = buf.slice(0, nl);
      buf = buf.slice(nl + 1);
      if (!line.trim()) continue;
      void (async () => {
        let out;
        try {
          const msg = JSON.parse(line);
          const fn = handlers[msg.cmd];
          if (!fn) out = { ok: false, error: `unknown cmd ${msg.cmd}` };
          else out = await fn(msg.payload ?? {});
        } catch (err) {
          out = { ok: false, error: err instanceof Error ? err.message : String(err), code: err?.code };
        }
        try { sock.write(JSON.stringify({ id: JSON.parse(line).id, ...out }) + '\n'); } catch { /* socket gone */ }
      })();
    }
  });
});

if (fs.existsSync(ctlSocketPath)) fs.rmSync(ctlSocketPath);
await new Promise((resolve) => ctlServer.listen(ctlSocketPath, () => resolve()));
fs.chmodSync(ctlSocketPath, 0o600);

const web = sub.webHandle;
fs.writeFileSync(infoFile, JSON.stringify({
  home,
  socketPath: rt.socketPath,
  ctlSocket: ctlSocketPath,
  webPort: web.port,
  publicOrigin: web.publicOrigin,
  wssPort: sub.wssHandle.port,
  pid: process.pid,
}) + '\n', { mode: 0o600 });

let stopping = false;
async function shutdown(code = 0) {
  if (stopping) return;
  stopping = true;
  clearInterval(attemptSyncTimer);
  try { await rt.stop({ graceMs: 500 }); } catch { /* ignore */ }
  try { ctlServer.close(); } catch { /* ignore */ }
  process.exit(code);
}

process.on('SIGTERM', () => { void shutdown(0); });
process.on('SIGINT', () => { void shutdown(0); });
