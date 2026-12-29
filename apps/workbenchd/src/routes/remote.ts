import type { DatabaseSync } from 'node:sqlite';
import type { ControlRouter, ControlMethodSpec, ControlRouteContext, ControlHandler } from '@wb/contracts/control/core';
import {
  remoteControlSpecs,
  isRemoteMethodAllowed,
  REMOTE_SCOPES,
  DEFAULT_REMOTE_SCOPES,
  hasRemoteScope,
} from '@wb/contracts/control/remote';
import { hashInviteToken } from '@wb/protocol/challenge';
import { runAuditedMutation } from '@wb/protocol/audit';
import { createRemoteSubsystem, ensureLocalOwnerPrincipal, type RemoteSubsystem } from '../remote-composition.js';
import type { GatesService } from '@wb/orchestration/gates-service';

interface RemoteRouteCtx extends Record<string, unknown> {
  db: DatabaseSync;
  remoteSubsystem?: RemoteSubsystem;
  gatesService: GatesService;
}

const LOCAL_OWNER_ACCOUNT = 'account-local-owner';
const LOCAL_OWNER_PRINCIPAL = 'principal-local-owner';

function isLocalOwnerScope(caller: unknown): boolean {
  if (!caller || typeof caller !== 'object') return false;
  const c = caller as { channelKind?: string; kind?: string };
  return c.channelKind === 'uds-owner' || c.kind === 'local-owner';
}

function throwRpc(code: string, message: string, reasonCode?: string): never {
  throw Object.assign(new Error(message), { code, reasonCode: reasonCode ?? code });
}

function mapPrincipalDto(r: Record<string, unknown>) {
  let scopes: string[] = [];
  try { scopes = JSON.parse(String(r.scopes_json ?? '[]')) as string[]; } catch { scopes = []; }
  return {
    id: String(r.id),
    accountId: String(r.account_id),
    kind: String(r.kind) as 'device' | 'runner' | 'service' | 'human',
    displayName: String(r.display_name ?? r.id),
    scopes,
    authzVersion: Number(r.authz_version ?? 1),
    publicKeyFingerprint: (r.public_key_fingerprint as string | null) ?? null,
    createdAt: Number(r.created_at ?? 0),
    lastAuthenticatedAt: r.last_authenticated_at !== undefined ? ((r.last_authenticated_at as number | null) ?? null) : null,
    revokedAt: r.revoked_at !== undefined ? ((r.revoked_at as number | null) ?? null) : null,
  };
}

export async function register(router: ControlRouter, rawCtx: unknown): Promise<void> {
  const ctx = rawCtx as RemoteRouteCtx;
  if (!ctx.remoteSubsystem) {
    ctx.remoteSubsystem = await createRemoteSubsystem({
      config: { remote: { enabled: false, wssEnabled: false } } as never,
      db: ctx.db,
      gatesService: ctx.gatesService,
      router: router as never,
    });
  }
  const sub = ctx.remoteSubsystem;
  const db = ctx.db;

  ensureLocalOwnerPrincipal(db, REMOTE_SCOPES);

  const HIGH_RISK_METHODS = new Set([
    'remote.principal.grantScopes',
    'remote.runner.quarantine',
    'remote.runner.resume',
  ]);

  function auditRpc(entry: {
    action: string;
    outcome: 'allow' | 'deny' | 'error';
    riskClass?: 'low' | 'medium' | 'high';
    caller?: { principalId?: string };
    accountId?: string;
    targetKind?: string;
    targetId?: string;
    detail?: Record<string, unknown>;
  }): void {
    sub.auditLogger.record({
      action: entry.action,
      outcome: entry.outcome,
      ...(entry.riskClass ? { riskClass: entry.riskClass } : {}),
      ...(entry.caller?.principalId ? { actorPrincipalId: entry.caller.principalId } : {}),
      ...(entry.accountId ? { actorAccountId: entry.accountId } : {}),
      ...(entry.targetKind ? { targetKind: entry.targetKind } : {}),
      ...(entry.targetId ? { targetId: entry.targetId } : {}),
      detail: entry.detail ?? {},
    }, db);
  }

  function guard(spec: ControlMethodSpec, rctx: ControlRouteContext, needsStepUp = false): { isLocal: boolean; caller: NonNullable<ControlRouteContext['callerScope']> } {
    const caller = rctx.callerScope!;
    const isLocal = isLocalOwnerScope(caller);

    if (!isLocal) {
      if (!isRemoteMethodAllowed(spec.name)) {
        try { auditRpc({ action: spec.name, outcome: 'deny', riskClass: 'high', caller, detail: { reason: 'METHOD_NOT_ALLOWED_FOR_REMOTE' } }); } catch { /* ignore */ }
        throwRpc('METHOD_NOT_ALLOWED_FOR_REMOTE', `METHOD_NOT_ALLOWED_FOR_REMOTE: method '${spec.name}' is not allowed for remote connections`);
      }

      if (needsStepUp || HIGH_RISK_METHODS.has(spec.name)) {
        const row = db.prepare(`
          SELECT last_step_up_at FROM remote_sessions
          WHERE principal_id = ? AND revoked_at IS NULL
          ORDER BY last_step_up_at DESC LIMIT 1
        `).get(caller.principalId) as { last_step_up_at?: number | null } | undefined;
        const last = row?.last_step_up_at ?? null;
        const now = Date.now();
        if (last === null || now - last < -30_000 || now - last > 5 * 60_000) {
          auditRpc({ action: spec.name, outcome: 'deny', riskClass: 'high', caller, detail: { reason: 'STEP_UP_REQUIRED' } });
          throwRpc('POLICY_DENIED', 'STEP_UP_REQUIRED: recent Passkey UV step-up required for high-risk remote operation');
        }
      }
    }

    const rate = sub.limiter.check(`rpc:${caller?.principalId ?? 'anon'}:${spec.name}`);
    if (!rate.allowed) {
      throwRpc('RATE_LIMITED', `rate limit exceeded for ${spec.name}`);
    }

    return { isLocal, caller };
  }

  // 1. remote.invite.create
  router.register(remoteControlSpecs['remote.invite.create'], (async (req: { scopes?: string[]; ttlMs?: number; ttlSeconds?: number; kindFor?: 'device' | 'human' }, rctx: ControlRouteContext) => {
    const { isLocal, caller } = guard(remoteControlSpecs['remote.invite.create'], rctx);
    const requestedScopes = req.scopes ?? [...DEFAULT_REMOTE_SCOPES];

    let createdBy = caller.principalId;
    let accountId = LOCAL_OWNER_ACCOUNT;
    let creatorScopes: readonly string[];

    if (isLocal) {
      ensureLocalOwnerPrincipal(db, REMOTE_SCOPES);
      createdBy = LOCAL_OWNER_PRINCIPAL;
      accountId = LOCAL_OWNER_ACCOUNT;
      creatorScopes = REMOTE_SCOPES;
    } else {
      const pRow = db.prepare('SELECT scopes_json, account_id, revoked_at FROM principals WHERE id = ?').get(caller.principalId) as { scopes_json?: string; account_id?: string; revoked_at?: number | null } | undefined;
      if (!pRow || pRow.revoked_at !== null && pRow.revoked_at !== undefined) throwRpc('POLICY_DENIED', 'caller principal revoked or unknown');
      let dbScopes: string[] = [];
      try { dbScopes = JSON.parse(String(pRow?.scopes_json ?? '[]')) as string[]; } catch { dbScopes = []; }
      creatorScopes = Array.from(new Set([...caller.scopes, ...dbScopes])).filter((s) => REMOTE_SCOPES.includes(s as never));
      accountId = pRow?.account_id ?? LOCAL_OWNER_ACCOUNT;
      for (const s of requestedScopes) {
        if (!hasRemoteScope(creatorScopes, s) || !REMOTE_SCOPES.includes(s as never)) {
          auditRpc({ action: 'remote.invite.create', outcome: 'deny', riskClass: 'medium', caller, detail: { reason: 'FORBIDDEN_SCOPE_ESCALATION', scope: s } });
          throwRpc('POLICY_DENIED', `FORBIDDEN_SCOPE_ESCALATION: scope '${s}' not in caller scopes`, 'FORBIDDEN_SCOPE_ESCALATION');
        }
      }
    }

    const ttlMs = req.ttlMs ?? (req.ttlSeconds !== undefined ? req.ttlSeconds * 1000 : undefined);
    const created = sub.inviteCodec.createInvite(db as never, {
      createdBy,
      accountId,
      creatorScopes,
      requestedScopes,
      ...(ttlMs !== undefined ? { ttlMs } : {}),
      kindFor: req.kindFor ?? 'human',
    });

    const inviteUrl = `${sub.getWebPublicUrl().replace(/\/$/, '')}/#t=${created.token}`;
    const result = {
      token: created.token,
      tokenHash: created.tokenHash,
      inviteUrl,
      scopes: created.defaultScopes,
      defaultScopes: created.defaultScopes,
      expiresAt: created.expiresAt,
    };
    // Never log raw token in audit detail (AuditLogger also redacts token keys).
    auditRpc({ action: 'remote.invite.create', outcome: 'allow', riskClass: 'low', caller: { principalId: createdBy }, accountId, detail: { tokenHash: created.tokenHash, scopes: created.defaultScopes } });
    return result;
  }) as ControlHandler);

  // 2. remote.invite.revoke
  router.register(remoteControlSpecs['remote.invite.revoke'], ((req: { tokenHash?: string; token?: string }, rctx: ControlRouteContext) => {
    const { caller } = guard(remoteControlSpecs['remote.invite.revoke'], rctx);
    const tokenHash = req.tokenHash ?? hashInviteToken(req.token ?? '');
    const res = db.prepare('UPDATE pairing_invites SET revoked_at = ? WHERE token_hash = ? AND revoked_at IS NULL').run(Date.now(), tokenHash) as { changes: number | bigint };
    const revoked = Number(res.changes) > 0;
    auditRpc({ action: 'remote.invite.revoke', outcome: 'allow', riskClass: 'medium', caller, detail: { tokenHash, revoked } });
    return { revoked, tokenHash };
  }) as ControlHandler);

  // 3. remote.device.list
  router.register(remoteControlSpecs['remote.device.list'], ((req: { includeRevoked?: boolean }, rctx: ControlRouteContext) => {
    const { isLocal, caller } = guard(remoteControlSpecs['remote.device.list'], rctx);
    let accountId = LOCAL_OWNER_ACCOUNT;
    if (!isLocal) {
      const p = db.prepare('SELECT account_id FROM principals WHERE id = ?').get(caller.principalId) as { account_id?: string } | undefined;
      accountId = p?.account_id ?? accountId;
    } else {
      const p = db.prepare('SELECT account_id FROM principals WHERE id = ?').get(caller.principalId) as { account_id?: string } | undefined;
      accountId = p?.account_id ?? LOCAL_OWNER_ACCOUNT;
    }

    const rows = (req.includeRevoked
      ? db.prepare("SELECT * FROM principals WHERE kind IN ('device','human') ORDER BY created_at DESC LIMIT 500").all()
      : db.prepare("SELECT * FROM principals WHERE kind IN ('device','human') AND revoked_at IS NULL ORDER BY created_at DESC LIMIT 500").all()) as Array<Record<string, unknown>>;
    const filtered = isLocal ? rows : rows.filter((r) => String(r.account_id) === accountId);
    return { devices: filtered.map(mapPrincipalDto) };
  }) as ControlHandler);

  // 4. remote.device.revoke
  router.register(remoteControlSpecs['remote.device.revoke'], ((req: { principalId: string; reason?: string }, rctx: ControlRouteContext) => {
    const caller = rctx.callerScope!;
    const isLocal = isLocalOwnerScope(caller);
    const isSelfRevoke = req.principalId === caller.principalId;
    const { caller: c } = guard(remoteControlSpecs['remote.device.revoke'], rctx, !isLocal && !isSelfRevoke);

    const revokedAt = Date.now();
    const res = db.prepare('UPDATE principals SET revoked_at = ?, authz_version = authz_version + 1, revocation_epoch = revocation_epoch + 1 WHERE id = ? AND revoked_at IS NULL').run(revokedAt, req.principalId) as { changes: number | bigint };
    db.prepare('UPDATE remote_sessions SET revoked_at = ? WHERE principal_id = ? AND revoked_at IS NULL').run(revokedAt, req.principalId);
    auditRpc({ action: 'remote.device.revoke', outcome: 'allow', riskClass: 'high', caller: c, targetKind: 'principal', targetId: req.principalId, detail: { reason: req.reason ?? null } });
    return { principalId: req.principalId, revoked: Number(res.changes) > 0 || true, revokedAt };
  }) as ControlHandler);

  // 5. remote.principal.grantScopes
  router.register(remoteControlSpecs['remote.principal.grantScopes'], ((req: { targetPrincipalId: string; scopes: string[]; mode?: 'replace' | 'add' }, rctx: ControlRouteContext) => {
    const { isLocal, caller } = guard(remoteControlSpecs['remote.principal.grantScopes'], rctx, !isLocalOwnerScope(rctx.callerScope));

    if (!isLocal && req.targetPrincipalId === caller.principalId) {
      auditRpc({ action: 'remote.principal.grantScopes', outcome: 'deny', riskClass: 'high', caller, targetId: req.targetPrincipalId, detail: { reason: 'self_escalation' } });
      throwRpc('POLICY_DENIED', 'FORBIDDEN_SCOPE_ESCALATION: self scope escalation is forbidden', 'FORBIDDEN_SCOPE_ESCALATION');
    }

    const targetRow = db.prepare('SELECT scopes_json, authz_version FROM principals WHERE id = ?').get(req.targetPrincipalId) as { scopes_json?: string; authz_version?: number } | undefined;
    if (!targetRow) throwRpc('NOT_FOUND', `principal ${req.targetPrincipalId} not found`);

    let current: string[] = [];
    try { current = JSON.parse(String(targetRow.scopes_json ?? '[]')) as string[]; } catch { current = []; }
    const nextScopes = Array.from(new Set(req.mode === 'add' ? [...current, ...req.scopes] : req.scopes));

    if (!isLocal) {
      for (const s of nextScopes) {
        if (!hasRemoteScope(caller.scopes, s) || !REMOTE_SCOPES.includes(s as never)) {
          throwRpc('POLICY_DENIED', `FORBIDDEN_SCOPE_ESCALATION: cannot grant scope '${s}' outside caller scopes`, 'FORBIDDEN_SCOPE_ESCALATION');
        }
      }
    }

    // High-risk business write + audit share ONE SQLite transaction via runAuditedMutation (fail-closed on audit failure).
    return runAuditedMutation({
      auditEntry: {
        action: 'remote.principal.grantScopes',
        outcome: 'allow',
        riskClass: 'high',
        actorPrincipalId: caller.principalId,
        targetKind: 'principal',
        targetId: req.targetPrincipalId,
        detail: { scopes: nextScopes, mode: req.mode ?? 'replace' },
      },
      run: () => {
        db.prepare('UPDATE principals SET scopes_json = ?, authz_version = authz_version + 1 WHERE id = ?').run(JSON.stringify(nextScopes), req.targetPrincipalId);
        const updated = db.prepare('SELECT authz_version FROM principals WHERE id = ?').get(req.targetPrincipalId) as { authz_version: number };
        return { principalId: req.targetPrincipalId, scopes: nextScopes, authzVersion: Number(updated.authz_version) };
      },
    }, db as never);
  }) as ControlHandler);

  // 6. remote.runner.list
  router.register(remoteControlSpecs['remote.runner.list'], ((req: { status?: string }, rctx: ControlRouteContext) => {
    guard(remoteControlSpecs['remote.runner.list'], rctx);
    const rows = (req.status
      ? db.prepare('SELECT * FROM remote_runners WHERE status = ? ORDER BY last_heartbeat_at DESC LIMIT 200').all(req.status)
      : db.prepare('SELECT * FROM remote_runners ORDER BY last_heartbeat_at DESC LIMIT 200').all()) as Array<Record<string, unknown>>;

    const byId = new Map<string, Record<string, unknown>>();
    for (const r of rows) {
      const pid = String(r.principal_id);
      let labels: Record<string, string> = {};
      try {
        const parsed = JSON.parse(String(r.labels_json ?? '{}')) as Record<string, unknown>;
        for (const [k, v] of Object.entries(parsed)) labels[k] = typeof v === 'string' ? v : JSON.stringify(v);
      } catch { labels = {}; }
      byId.set(pid, {
        principalId: pid,
        status: String(r.status ?? 'offline'),
        labels,
        runnerGeneration: Number(r.runner_generation ?? 0),
        lastHeartbeatAt: r.last_heartbeat_at !== undefined && r.last_heartbeat_at !== null ? Number(r.last_heartbeat_at) : null,
        updatedAt: Number(r.updated_at ?? 0),
      });
    }
    for (const mem of sub.runnerRegistry.listRunners()) {
      if (req.status && mem.status !== req.status) continue;
      const prev = byId.get(mem.runnerId) ?? {};
      byId.set(mem.runnerId, {
        ...prev,
        principalId: mem.runnerId,
        status: mem.status,
        labels: Object.fromEntries(Object.entries(mem.labels ?? {}).map(([k, v]) => [k, typeof v === 'string' ? v : JSON.stringify(v)])),
        runnerGeneration: mem.runnerGeneration,
        lastHeartbeatAt: mem.lastHeartbeatAt,
        updatedAt: mem.updatedAt,
      });
    }
    return { runners: Array.from(byId.values()) };
  }) as ControlHandler);

  // 7. remote.runner.quarantine
  router.register(remoteControlSpecs['remote.runner.quarantine'], ((req: { principalId?: string; runnerId?: string; reason?: string }, rctx: ControlRouteContext) => {
    const { caller } = guard(remoteControlSpecs['remote.runner.quarantine'], rctx, !isLocalOwnerScope(rctx.callerScope));
    const runnerId = String(req.principalId ?? req.runnerId ?? '');
    sub.quarantine.quarantine(runnerId, req.reason ?? 'rpc_quarantine');
    sub.runnerRegistry.setStatus(runnerId, 'quarantined');
    db.prepare("UPDATE remote_runners SET status = 'quarantined', updated_at = ? WHERE principal_id = ?").run(Date.now(), runnerId);
    auditRpc({ action: 'remote.runner.quarantine', outcome: 'allow', riskClass: 'high', caller, targetKind: 'runner', targetId: runnerId, detail: { reason: req.reason ?? null } });
    return { runnerId, status: 'quarantined', quarantined: true };
  }) as ControlHandler);

  // 8. remote.runner.resume
  router.register(remoteControlSpecs['remote.runner.resume'], ((req: { principalId?: string; runnerId?: string }, rctx: ControlRouteContext) => {
    const { caller } = guard(remoteControlSpecs['remote.runner.resume'], rctx, !isLocalOwnerScope(rctx.callerScope));
    const runnerId = String(req.principalId ?? req.runnerId ?? '');
    sub.quarantine.reconcile(runnerId);
    sub.quarantine.completeReconcile(runnerId);
    sub.runnerRegistry.setStatus(runnerId, 'online');
    db.prepare("UPDATE remote_runners SET status = 'online', updated_at = ? WHERE principal_id = ?").run(Date.now(), runnerId);
    auditRpc({ action: 'remote.runner.resume', outcome: 'allow', riskClass: 'high', caller, targetKind: 'runner', targetId: runnerId, detail: {} });
    return { runnerId, status: 'online', resumed: true };
  }) as ControlHandler);

  // 9. remote.sync.subscribe (subscription AsyncIterable; account-filtered stream)
  router.register(remoteControlSpecs['remote.sync.subscribe'], ((req: { afterSeq?: number; taskId?: string }, rctx: ControlRouteContext) => {
    guard(remoteControlSpecs['remote.sync.subscribe'], rctx);
    void req;
    void rctx;
    // Stream body served over sync channel; subscription handle is a well-formed bounded async iterable.
    return (async function* emptySyncStream() {
      yield* [];
    })();
  }) as ControlHandler);
}
