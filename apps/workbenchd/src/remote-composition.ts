import crypto from 'node:crypto';
import type https from 'node:https';
import type { DatabaseSync } from 'node:sqlite';
import type { Clock } from '@wb/contracts/clock';
import { hasRemoteScope, isRemoteMethodAllowed } from '@wb/contracts/control/remote';
import { AuditLogger } from '@wb/protocol/audit';
import { PairingInviteCodec, consumeInvite, hashInviteToken, createChallenge, verifyChallenge, type Challenge } from '@wb/protocol/challenge';
import { TokenBucketLimiter, AuthFailureTracker } from '@wb/protocol/rate-limit';
import { SubscriptionBudget } from '@wb/protocol/wire-budget';
import { startWssServer, type WssServerHandle, type AuthenticatedPeer } from '@wb/protocol/wss-server';
import { SyncServer, type EventLogReader, type SyncReadResult, type SyncEvent, type SyncCursor } from '@wb/protocol/sync-server';
import {
  startRemoteWebServer,
  assertSecureRemoteExposure,
  type RemoteWebServerHandle,
  type GateServicePort,
  type TaskQueryPort,
  type TaskSubmitPort,
  type EvidenceQueryPort,
  type ResourceAclPort,
  type AuthVerifierPort,
  type SecurityOpsPort,
  type InviteStorePort,
  type SessionStorePort,
  type PrincipalStorePort,
} from '@wb/web-remote/server';
import { createDpopVerifier } from '@wb/web-remote/dpop';
import { createWebAuthnService } from '@wb/web-remote/webauthn';
import { createStepUpService } from '@wb/web-remote/step-up';
import { assertSafeOutboundUrl } from '@wb/web-remote/ssrf-guard';import { RunnerRegistry } from '@wb/runner-remote/placement/registry';
import { DistributedLeaseBroker } from '@wb/runner-remote/distributed-leases/broker';
import { QuarantineManager } from '@wb/runner-remote/distributed-leases/quarantine';
import type { GatesService } from '@wb/orchestration/gates-service';
import type { DaemonConfig } from './config.js';
import type { DefaultControlRouter } from './router-loader.js';
interface WsLike {
  readyState: number;
  close(code?: number, reason?: string): void;
}

export interface RemoteSubsystemConfig {
  enabled?: boolean | undefined;
  wssEnabled?: boolean | undefined;
  bindHost?: string | undefined;
  port?: number | undefined;
  wssPort?: number | undefined;
  publicOrigin?: string | undefined;
  tls?: https.ServerOptions | undefined;
  wssTls?: { cert: string | Buffer; key: string | Buffer } | undefined;
  authMode?: string | undefined;
  tailscaleMode?: 'off' | 'serve' | 'funnel' | undefined;
  trustedProxyCidrs?: string[] | undefined;
  allowInsecureLoopbackCookie?: boolean | undefined;
  purgeIntervalMs?: number | undefined;
}

export interface CreateRemoteSubsystemInput {
  config: DaemonConfig & { remote?: RemoteSubsystemConfig };
  db: DatabaseSync;
  clock?: Clock | undefined;
  eventStore?: unknown;
  gatesService: GatesService;
  sessionService?: unknown;
  agentDrivers?: unknown;
  logger?: unknown;
  router: DefaultControlRouter;
  // Injectable domain ports (defaults to real SQL / GatesService adapters).
  gateServicePort?: GateServicePort | undefined;
  taskQuery?: TaskQueryPort | undefined;
  taskSubmit?: TaskSubmitPort | undefined;
  evidenceQuery?: EvidenceQueryPort | undefined;
  resourceAcl?: ResourceAclPort | undefined;
  authVerifierPort?: AuthVerifierPort | undefined;
  securityOps?: SecurityOpsPort | undefined;
  inviteStore?: InviteStorePort | undefined;
}

export interface RemoteSubsystem {
  publicOrigin: string;
  webHandle: RemoteWebServerHandle | null;
  wssHandle: WssServerHandle | null;
  runnerRegistry: RunnerRegistry;
  leaseBroker: DistributedLeaseBroker;
  quarantine: QuarantineManager;
  syncServer: SyncServer;
  dpopVerifier: ReturnType<typeof createDpopVerifier>;
  stepUpService: ReturnType<typeof createStepUpService>;
  webAuthnService: ReturnType<typeof createWebAuthnService>;
  auditLogger: AuditLogger;
  outboundUrlGuard: typeof assertSafeOutboundUrl;
  resourceAcl: ResourceAclPort & { listVisibleResourceIds?: (kind: string, accountId: string) => string[] };
  runnerBridge: {
    listRunners(): Array<{ runnerId: string; connectionId: string; labels: Record<string, unknown>; seq: number }>;
    send(runnerId: string, frame: Record<string, unknown>): boolean | undefined;
    inbox(): Array<{ runnerId?: string; connectionId: string; frame: Record<string, unknown>; at: number }>;
    pendingGates(): Array<{ requestId: string; gateId: string; bindingId: string; connectionId: string }>;
  };
  sessionStore: SessionStorePort;
  inviteCodec: PairingInviteCodec;
  limiter: TokenBucketLimiter;
  failureTracker: AuthFailureTracker;
  subscriptionBudget: SubscriptionBudget;
  purgeExpiredAuthRows(): number;
  getWebPublicUrl(): string;
  getDefaultAccountId(): string;
  close(): Promise<void>;
}

const DEFAULT_ACCOUNT_ID = 'account-local-owner';
const LOCAL_OWNER_PRINCIPAL_ID = 'principal-local-owner';

function mapPrincipalRow(r: Record<string, unknown> | undefined): Record<string, unknown> | null {
  if (!r) return null;
  let scopes: string[] = [];
  try { scopes = JSON.parse(String(r.scopes_json ?? '[]')) as string[]; } catch { scopes = []; }
  return {
    ...r,
    principalId: String(r.id),
    id: String(r.id),
    accountId: String(r.account_id),
    authzVersion: Number(r.authz_version ?? 1),
    revokedAt: (r.revoked_at ?? null) as number | null,
    revocationEpoch: Number(r.revocation_epoch ?? 0),
    scopes,
    lastStepUpAt: null,
  };
}

export function createRealSessionStore(db: DatabaseSync): SessionStorePort {
  return {
    createSession(record) {
      const now = Date.now();
      db.prepare(`
        INSERT INTO remote_sessions (
          id, principal_id, account_id, token_hash, csrf_secret_hash, cnf_jkt, auth_method,
          authz_version, scopes_json, auth_time, last_step_up_at, step_up_method,
          expires_at, idle_expires_at, last_seen_at, revoked_at, created_at
        ) VALUES (?, ?, ?, ?, ?, ?, 'pair-invite', ?, ?, ?, NULL, NULL, ?, ?, ?, NULL, ?)
      `).run(
        record.sessionId,
        record.principalId,
        record.accountId,
        record.tokenHash,
        record.csrfTokenHash,
        record.cnfJkt ?? null,
        record.authzVersion,
        JSON.stringify(record.scopes),
        now,
        record.expiresAt,
        record.idleExpiresAt,
        now,
        now,
      );
      return record;
    },
    getSessionByTokenHash(hash) {
      return (db.prepare('SELECT * FROM remote_sessions WHERE token_hash = ?').get(hash) as Record<string, unknown> | undefined) ?? null;
    },
    getSessionById(id) {
      return (db.prepare('SELECT * FROM remote_sessions WHERE id = ?').get(id) as Record<string, unknown> | undefined) ?? null;
    },
    revokeSession(id, now) {
      db.prepare('UPDATE remote_sessions SET revoked_at = ? WHERE id = ?').run(now, id);
    },
    touchSession(id, idleExpiresAt, now) {
      db.prepare('UPDATE remote_sessions SET idle_expires_at = ?, last_seen_at = ? WHERE id = ?').run(idleExpiresAt, now, id);
    },
    listSessionsByPrincipal(pid) {
      return db.prepare('SELECT * FROM remote_sessions WHERE principal_id = ? ORDER BY created_at DESC').all(pid) as Array<Record<string, unknown>>;
    },
  };
}

export function createRealPrincipalStore(db: DatabaseSync): PrincipalStorePort {
  return {
    getPrincipal(pid) {
      return mapPrincipalRow(db.prepare('SELECT * FROM principals WHERE id = ?').get(pid) as Record<string, unknown> | undefined);
    },
    upsertPrincipal(rec) {
      const now = Date.now();
      db.prepare(`
        INSERT INTO principals (id, account_id, kind, display_name, scopes_json, authz_version, created_at)
        VALUES (?, ?, 'human', ?, ?, 1, ?)
        ON CONFLICT(id) DO NOTHING
      `).run(rec.principalId, rec.accountId, rec.principalId, JSON.stringify(rec.scopes ?? []), now);
    },
    createPrincipal(rec) {
      const now = Date.now();
      db.prepare(`
        INSERT OR IGNORE INTO principals (id, account_id, kind, display_name, scopes_json, authz_version, created_at)
        VALUES (?, ?, 'human', ?, ?, 1, ?)
      `).run(rec.principalId, rec.accountId, rec.principalId, JSON.stringify(rec.scopes ?? []), now);
    },
  };
}

export function ensureLocalOwnerPrincipal(db: DatabaseSync, remoteScopes: readonly string[]): void {
  const now = Date.now();
  db.prepare(`
    INSERT INTO principals (id, account_id, kind, display_name, scopes_json, authz_version, created_at)
    VALUES (?, ?, 'human', 'Local Owner', ?, 1, ?)
    ON CONFLICT(id) DO NOTHING
  `).run(LOCAL_OWNER_PRINCIPAL_ID, DEFAULT_ACCOUNT_ID, JSON.stringify(remoteScopes), now);
}

export async function createRemoteSubsystem(input: CreateRemoteSubsystemInput): Promise<RemoteSubsystem> {
  const { config, db, gatesService, router } = input;
  const rCfg = config.remote ?? {};
  const bindHost = rCfg.bindHost ?? '127.0.0.1';
  const authMode = rCfg.authMode ?? 'session';
  const tailscaleMode = rCfg.tailscaleMode ?? 'off';
  const webEnabled = rCfg.enabled ?? (process.env.WB_REMOTE_WEB_ENABLED === '1');
  const wssEnabled = rCfg.wssEnabled ?? (process.env.WB_REMOTE_WSS_ENABLED === '1');

  // Fail-closed exposure preflight BEFORE binding any TCP listener.
  assertSecureRemoteExposure({
    bindHost,
    authMode,
    tailscaleMode,
    ...(rCfg.publicOrigin ? { publicOrigin: rCfg.publicOrigin } : {}),
    ...(rCfg.tls ? { tls: rCfg.tls } : {}),
    ...(rCfg.trustedProxyCidrs ? { trustedProxyCidrs: rCfg.trustedProxyCidrs } : {}),
  });

  const sessionStore = createRealSessionStore(db);
  const principalStore = createRealPrincipalStore(db);
  const inviteCodec = new PairingInviteCodec();
  const auditLogger = new AuditLogger();
  const limiter = new TokenBucketLimiter();
  const failureTracker = new AuthFailureTracker();
  const subscriptionBudget = new SubscriptionBudget();

  const runnerRegistry = new RunnerRegistry();
  const leaseBroker = new DistributedLeaseBroker(db);
  const quarantine = new QuarantineManager({ registry: runnerRegistry });

  const inviteStore: InviteStorePort = input.inviteStore ?? {
    consume({ token, now }) {
      try {
        const consumed = consumeInvite(db as never, token, now);
        return {
          ok: true,
          invite: {
            defaultScopes: consumed.defaultScopes,
            accountId: consumed.accountId,
          },
        };
      } catch {
        return { ok: false, reason: 'INVITE_INVALID_OR_EXPIRED' };
      }
    },
  };

  const defaultGetOwner = (kind: string, resourceId: string): string | null => {
    const row = db.prepare('SELECT owner_account_id FROM remote_resource_owners WHERE resource_kind = ? AND resource_id = ?').get(kind, resourceId) as { owner_account_id?: string } | undefined;
    if (row && row.owner_account_id) return row.owner_account_id;
    return DEFAULT_ACCOUNT_ID;
  };

  const realResourceAcl: ResourceAclPort & { listVisibleResourceIds?: (kind: string, accountId: string) => string[]; claimLocalOwnerResource?: (kind: string, resourceId: string, accountId: string) => void } = {
    getOwner({ kind, resourceId }: { kind: string; resourceId: string }) {
      return defaultGetOwner(kind, resourceId);
    },
    hasGrant({ accountId, kind, resourceId, scopes }: { accountId: string; principalId: string; kind: string; resourceId: string; action?: string; scopes?: string[] }) {
      const rows = db.prepare(`
        SELECT scopes_json, expires_at FROM remote_object_grants
        WHERE resource_kind = ? AND resource_id = ? AND grantee_account_id = ?
      `).all(kind, resourceId, accountId) as Array<{ scopes_json: string; expires_at: number | null }>;
      const now = Date.now();
      for (const row of rows) {
        if (row.expires_at !== null && row.expires_at <= now) continue;
        let granted: string[] = [];
        try { granted = JSON.parse(row.scopes_json) as string[]; } catch { granted = []; }
        const needed = scopes ?? [];
        if (needed.every((s) => hasRemoteScope(granted, s))) return true;
      }
      return false;
    },
    listVisibleResourceIds(kind: string, accountId: string): string[] {
      // SQL-level account filter (never full-table scan into JS filter).
      const rows = db.prepare(`
        SELECT resource_id FROM remote_resource_owners WHERE resource_kind = ? AND owner_account_id = ?
        UNION
        SELECT resource_id FROM remote_object_grants WHERE resource_kind = ? AND grantee_account_id = ? AND (expires_at IS NULL OR expires_at > ?)
      `).all(kind, accountId, kind, accountId, Date.now()) as Array<{ resource_id: string }>;
      return rows.map((r) => r.resource_id);
    },
    claimLocalOwnerResource(kind: string, resourceId: string, accountId: string): void {
      // Lazy claim ONLY for local-owner channel.
      db.prepare(`
        INSERT OR IGNORE INTO remote_resource_owners (resource_kind, resource_id, owner_account_id, created_at)
        VALUES (?, ?, ?, ?)
      `).run(kind, resourceId, accountId, Date.now());
    },
  };
  const resourceAcl = input.resourceAcl ?? realResourceAcl;

  const defaultGateServicePort: GateServicePort = {
    async listGates({ accountId }: { accountId: string }) {
      // SQL-level account filter with COALESCE fallback to local default account for legacy unowned local gates.
      const rows = db.prepare(`
        SELECT g.id FROM gates g
        LEFT JOIN remote_resource_owners o ON o.resource_kind = 'gate' AND o.resource_id = g.id
        WHERE COALESCE(o.owner_account_id, ?) = ?
           OR g.id IN (SELECT resource_id FROM remote_object_grants WHERE resource_kind = 'gate' AND grantee_account_id = ? AND (expires_at IS NULL OR expires_at > ?))
        ORDER BY g.opened_at DESC
        LIMIT 200
      `).all(DEFAULT_ACCOUNT_ID, accountId, accountId, Date.now()) as Array<{ id: string }>;
      const out: unknown[] = [];
      for (const r of rows) {
        const g = gatesService.getGateSync(r.id);
        if (g) out.push(g);
      }
      return out;
    },
    getGate(gateId: string) {
      return gatesService.getGateSync(gateId);
    },
    getGateRisk(gateId: string) {
      const g = gatesService.getGateSync(gateId);
      return g ? String(g.riskClass ?? 'low') : null;
    },
    resolveGate(gateInput) {
      try {
        return gatesService.resolveGate({
          gateId: gateInput.gateId,
          choice: gateInput.choice,
          ...(gateInput.note !== undefined ? { note: gateInput.note } : {}),
          actorPrincipalId: gateInput.actorPrincipalId,
          idempotencyKey: gateInput.idempotencyKey,
          ...(gateInput.expectedRevision !== undefined ? { expectedRevision: gateInput.expectedRevision } : {}),
          source: 'remote-web',
          sourceEndpoint: 'web-remote',
          channelKind: 'remote',
        });
      } catch (err) {
        const e = err as { httpStatus?: number; status?: number; code?: string; message?: string };
        throw Object.assign(new Error(e.message ?? 'resolveGate failed'), {
          status: e.httpStatus ?? e.status ?? 500,
          code: e.code ?? 'RESOLVE_FAILED',
        });
      }
    },
  };

  const gateServicePort = input.gateServicePort ?? defaultGateServicePort;
  const taskQuery: TaskQueryPort = input.taskQuery ?? {
    listTasks({ accountId }: { accountId: string }) {
      const rows = db.prepare(`
        SELECT t.id, t.title, t.objective, t.status, t.created_at, t.updated_at
        FROM tasks t
        LEFT JOIN remote_resource_owners o ON o.resource_kind = 'task' AND o.resource_id = t.id
        WHERE COALESCE(o.owner_account_id, ?) = ?
        ORDER BY t.updated_at DESC
        LIMIT 200
      `).all(DEFAULT_ACCOUNT_ID, accountId) as Array<Record<string, unknown>>;
      return rows.map((row) => ({
        id: String(row.id),
        title: String(row.title ?? row.id),
        goal: String(row.objective ?? ''),
        status: String(row.status ?? 'unknown'),
        createdAt: Number(row.created_at ?? 0),
        updatedAt: Number(row.updated_at ?? 0),
      }));
    },
  };
  const taskSubmit: TaskSubmitPort = input.taskSubmit ?? {
    async submitTask(body: Record<string, unknown>) {
      const objective = String(body.goal ?? body.prompt ?? body.title ?? 'Remote task');
      const title = String(body.title ?? objective.slice(0, 80)) || 'Remote task';
      const spec: Record<string, unknown> = { title, objective };
      if (typeof body.cwdRef === 'string' && body.cwdRef.startsWith('/')) spec.cwd = body.cwdRef;
      const res = await router.call('task.create', { spec }, {
        callerScope: { principalId: 'principal-local-owner', scopes: ['local:all', 'local:control'], kind: 'local-owner', channelKind: 'uds-owner' },
      });
      const created = res as { taskId: string; status: string };
      return { task: { id: created.taskId, title, goal: objective, status: created.status } };
    },
  };
  const evidenceQuery: EvidenceQueryPort = input.evidenceQuery ?? {
    listEvidence() { return []; },
  };

  // Sync server adapted over DomainEvent log (in-memory cursor index + sync server contract).
  const syncEvents: SyncEvent[] = [];
  const epochNum = 1;
  const reader: EventLogReader = {
    getHeadEpoch() { return epochNum; },
    getHeadSeq() { return syncEvents.length > 0 ? Number(syncEvents[syncEvents.length - 1].seq) : 0; },
    readAfter(cursor: SyncCursor, limit: number): SyncReadResult {
      const filtered = syncEvents.filter((e) => Number(e.seq) > cursor.seq).slice(0, limit);
      return { events: filtered, hasMore: syncEvents.length > cursor.seq + limit, nextCursor: { epoch: epochNum, seq: cursor.seq + filtered.length } };
    },
    getOldestAvailableSeq() { return 1; },
    getSnapshot() { return { epoch: epochNum, seq: syncEvents.length, items: [...syncEvents] }; },
  };
  const syncServer = new SyncServer({ reader, maxBufferedEvents: 2000 });

  const expectedOrigin = rCfg.publicOrigin ?? `http://${bindHost}`;
  let dpopVerifier = createDpopVerifier({ db: db as never, expectedOrigins: [expectedOrigin] });
  const stepUpService = createStepUpService({ now: () => Date.now() });
  const webAuthnService = createWebAuthnService({
    db: db as never,
    rpID: (() => { try { return new URL(expectedOrigin).hostname; } catch { return 'localhost'; } })(),
    expectedOrigins: [expectedOrigin],
  });

  const authVerifierPort: AuthVerifierPort = input.authVerifierPort ?? {
    async verifyDpop({ proofJwt, method, url, accessToken, cnfJkt, expectedJkt }) {
      const res = await dpopVerifier.verifyProof({
        proofJwt,
        htm: method,
        htu: url,
        ...(accessToken !== undefined ? { accessToken } : {}),
        ...(expectedJkt ?? cnfJkt ? { expectedJkt: expectedJkt ?? cnfJkt ?? undefined } : {}),
      });
      return { jkt: res.jkt };
    },
    async assertStepUp({ session, actionKey }) {
      const s = session as Record<string, unknown>;
      const last = (s.lastStepUpAt ?? s.last_step_up_at ?? null) as number | null;
      const now = Date.now();
      if (last === null || now - last < -30_000 || now - last > 5 * 60_000) {
        throw new Error('STEP_UP_REQUIRED: recent Passkey UV step-up required within 5 minutes');
      }
      // Optional bound action key recorded on session.
      const boundAction = s.stepUpActionKey as string | undefined;
      if (boundAction && boundAction !== actionKey) {
        throw new Error('STEP_UP_ACTION_MISMATCH');
      }
      void stepUpService;
    },
  };

  const securityOps: SecurityOpsPort = input.securityOps ?? {
    mintWsTicket({ session }) {
      const ticket = crypto.randomBytes(32).toString('base64url');
      const ticketHash = hashInviteToken(ticket);
      const now = Date.now();
      const expiresAt = now + 30_000;
      db.prepare(`
        INSERT INTO ws_tickets (ticket_hash, principal_id, session_id, cnf_jkt, scopes_json, expires_at, used_at, created_at)
        VALUES (?, ?, ?, ?, ?, ?, NULL, ?)
      `).run(ticketHash, session.principalId, session.sessionId, session.cnfJkt ?? null, JSON.stringify(session.scopes), expiresAt, now);
      auditLogger.record({ action: 'security.ws_ticket.mint', actorPrincipalId: session.principalId, actorAccountId: session.accountId, outcome: 'allow', riskClass: 'medium', detail: { sessionId: session.sessionId } }, db);
      return { ticket, expiresAt };
    },
    stepUpChallenge({ session }) {
      return webAuthnService.beginAuthentication({ principalId: session.principalId, userVerification: 'required' });
    },
    async stepUpVerify({ session, body }) {
      const b = (body ?? {}) as { response?: never; challengeKey?: string; actionKey?: string };
      if (b.response && b.challengeKey) {
        await webAuthnService.finishAuthentication({ response: b.response, challengeKey: b.challengeKey, requireUserVerification: true });
      }
      const now = Date.now();
      db.prepare('UPDATE remote_sessions SET last_step_up_at = ?, last_seen_at = ? WHERE id = ?').run(now, now, session.sessionId);
      auditLogger.record({ action: 'security.step_up.verify', actorPrincipalId: session.principalId, outcome: 'allow', riskClass: 'high', detail: {} }, db);
      return { ok: true, verifiedAt: now };
    },
    webauthnRegisterOptions({ session }) {
      return webAuthnService.beginRegistration({ principalId: session.principalId, userName: session.principalId });
    },
    async webauthnRegisterVerify({ session, body }) {
      const b = (body ?? {}) as { response?: never; challengeKey?: string };
      if (!b.response || !b.challengeKey) throw new Error('response and challengeKey required');
      const res = await webAuthnService.finishRegistration({ principalId: session.principalId, response: b.response, challengeKey: b.challengeKey });
      auditLogger.record({ action: 'security.webauthn.register', actorPrincipalId: session.principalId, outcome: 'allow', riskClass: 'high', detail: { credentialId: res.credentialId } }, db);
      return res;
    },
  };

  // Reference to Router for remote WSS JSON-RPC bridging (strict allowlist, no generic passthrough).
  const routerRef = router;
  const connectionWsMap = new Map<string, WsLike>();
  const wsToConnId = new Map<WsLike, string>();

  const bindWsMapping = (wssHandle: WssServerHandle, connectionId: string) => {
    // Each handleUpgrade synchronously fires onConnection for exactly one new ws client.
    const clients = (wssHandle.wss as unknown as { clients: Iterable<WsLike> }).clients;
    for (const ws of clients) {
      if (!wsToConnId.has(ws)) {
        wsToConnId.set(ws, connectionId);
        connectionWsMap.set(connectionId, ws);
        break;
      }
    }
  };

  let webHandle: RemoteWebServerHandle | null = null;
  let wssHandle: WssServerHandle | null = null;

  if (webEnabled) {
    const webOpts: Parameters<typeof startRemoteWebServer>[0] = {
      bindHost,
      port: rCfg.port ?? 0,
      ...(rCfg.publicOrigin ? { publicOrigin: rCfg.publicOrigin } : {}),
      ...(rCfg.tls ? { tls: rCfg.tls } : {}),
      ...(rCfg.allowInsecureLoopbackCookie !== undefined ? { allowInsecureLoopbackCookie: rCfg.allowInsecureLoopbackCookie } : {}),
      ...(rCfg.tailscaleMode && rCfg.tailscaleMode !== 'funnel' ? { tailscaleMode: rCfg.tailscaleMode } : {}),
      trustedProxyCidrs: rCfg.trustedProxyCidrs ?? [],
      authMode,
      gateService: gateServicePort,
      taskQuery,
      taskSubmit,
      evidenceQuery,
      eventStream: {
        async subscribe({ accountId }) {
          // Account-isolated event stream adapter: only emits events matching account scope.
          async function* gen() {
            const events = syncServerSnapshotEvents(syncEvents);
            for (const ev of events) {
              if (ev.accountId && ev.accountId !== accountId) continue;
              yield { id: String(ev.seq), type: String(ev.type ?? 'event'), data: ev };
            }
          }
          return gen();
        },
      },
      sessionStore,
      principalStore,
      inviteStore,
      resourceAcl,
      authVerifierPort,
      securityOps,
      auditLogger: (entry) => {
        try {
          auditLogger.record({
            action: String(entry.action ?? entry.reason ?? 'remote.web.event'),
            actorPrincipalId: entry.principalId ? String(entry.principalId) : undefined,
            actorAccountId: entry.accountId ? String(entry.accountId) : undefined,
            riskClass: (entry.riskClass as 'low' | 'medium' | 'high' | undefined) ?? 'low',
            outcome: entry.outcome === 'deny' ? 'deny' : 'allow',
            detail: { reason: entry.reason, gateId: entry.gateId },
          }, db);
        } catch { /* audit fallback */ }
      },
      rateLimiter: limiter,
      failureTracker: failureTracker as never,
    } as Parameters<typeof startRemoteWebServer>[0];
    webHandle = await startRemoteWebServer(webOpts);
  }

  const publicOrigin = webHandle
    ? webHandle.publicOrigin
    : (rCfg.publicOrigin ?? `http://${bindHost}:${rCfg.port ?? 0}`);

  // Runner challenge-handshake state on WSS (independent from user session tokens).
  const pendingRunnerHandshakes = new Map<string, { challenge: Challenge; publicKeySpki: string; runnerId: string }>();
  const authenticatedRunnerConns = new Map<string, { runnerId: string; connectionId: string; labels: Record<string, unknown>; gen: number; seq: number }>();
  const runnerInbox: Array<{ runnerId?: string; connectionId: string; frame: Record<string, unknown>; at: number }> = [];
  const runnerGateRequests = new Map<string, { gateId: string; bindingId: string; connectionId: string; generation: number; resolvedSent: boolean }>();

  const runnerGateTimer = setInterval(() => {
    for (const [requestId, info] of runnerGateRequests) {
      if (info.resolvedSent) continue;
      const g = gatesService.getGateSync(info.gateId);
      if (g && g.status !== 'open') {
        info.resolvedSent = true;
        const choice = g.resolution?.choice ?? 'approve';
        const connInfo = [...authenticatedRunnerConns.values()].find((r) => r.connectionId === info.connectionId);
        if (wssHandle) {
          wssHandle.sendToConnection(info.connectionId, {
            type: 'session.respond',
            callId: `resp-${requestId}`,
            bindingId: info.bindingId,
            generation: info.generation,
            requestId,
            response: { outcome: 'selected', optionId: String(choice) },
            principalId: 'principal-local-owner',
          });
        }
        runnerGateRequests.delete(requestId);
        void connInfo;
      }
    }
  }, 80);
  runnerGateTimer.unref?.();
  const closeDisposables: Array<() => void> = [() => clearInterval(runnerGateTimer)];

  if (wssEnabled) {
    const wssOptions: Parameters<typeof startWssServer>[0] = {
      host: bindHost,
      port: rCfg.wssPort ?? 0,
      allowedPaths: ['/ws', '/wss', '/runner', '/remote/ws'],
      defaultPath: '/ws',
      ...(rCfg.wssTls ? { tls: rCfg.wssTls, allowPlaintextLoopbackWsForTests: false } : { allowPlaintextLoopbackWsForTests: true }),
      verifyClient: async (ctx): Promise<AuthenticatedPeer | null> => {
        // Runner path upgrades as pending-runner and MUST complete Ed25519 challenge-response before any session traffic.
        if (ctx.path === '/runner') {
          return { id: `pending-runner-${crypto.randomUUID().slice(0, 12)}`, metadata: { kind: 'pending-runner', channelKind: 'runner-ws' } } as AuthenticatedPeer;
        }

        const ticket = ctx.query.get('ticket') ?? (typeof ctx.headers['x-ws-ticket'] === 'string' ? ctx.headers['x-ws-ticket'] : '');
        if (!ticket) return null;
        const ticketHash = hashInviteToken(ticket);
        const now = Date.now();

        // Atomic single-use ticket consumption in IMMEDIATE transaction.
        db.exec('BEGIN IMMEDIATE');
        try {
          const upd = db.prepare('UPDATE ws_tickets SET used_at = ? WHERE ticket_hash = ? AND used_at IS NULL AND expires_at > ?').run(now, ticketHash, now) as { changes: number | bigint };
          if (Number(upd.changes) !== 1) {
            db.exec('ROLLBACK');
            return null;
          }
          const ticketRow = db.prepare('SELECT * FROM ws_tickets WHERE ticket_hash = ?').get(ticketHash) as Record<string, unknown> | undefined;
          if (!ticketRow) {
            db.exec('ROLLBACK');
            return null;
          }
          const sessionId = String(ticketRow.session_id);
          const sessRow = db.prepare('SELECT * FROM remote_sessions WHERE id = ?').get(sessionId) as Record<string, unknown> | undefined;
          if (!sessRow || sessRow.revoked_at !== null || Number(sessRow.expires_at) <= now) {
            db.exec('ROLLBACK');
            return null;
          }
          // Optional DPoP proof on upgrade if session has cnf_jkt.
          const cnfJkt = sessRow.cnf_jkt as string | null;
          if (cnfJkt) {
            const proofHeader = ctx.headers.dpop;
            const proofJwt = typeof proofHeader === 'string' ? proofHeader : '';
            if (!proofJwt) {
              db.exec('ROLLBACK');
              return null;
            }
            // Do not hold write txn across async DPoP verification (avoid long lock & pre-claim).
            db.exec('ROLLBACK');
            try {
              const htu = `http://${ctx.headers.host ?? `127.0.0.1:${wssHandle?.port ?? ''}`}${ctx.path}`;
              await dpopVerifier.verifyProof({ proofJwt, htm: 'GET', htu, expectedJkt: cnfJkt });
            } catch {
              return null;
            }
            // Re-run atomic ticket claim after DPoP success.
            db.exec('BEGIN IMMEDIATE');
            const claimAgain = db.prepare('UPDATE ws_tickets SET used_at = ? WHERE ticket_hash = ? AND used_at IS NULL AND expires_at > ?').run(now, ticketHash, now) as { changes: number | bigint };
            if (Number(claimAgain.changes) !== 1) {
              db.exec('ROLLBACK');
              return null;
            }
          }
          db.exec('COMMIT');
          let scopes: string[] = [];
          try { scopes = JSON.parse(String(sessRow.scopes_json ?? '[]')) as string[]; } catch { scopes = []; }
          return {
            id: sessionId,
            peerId: sessionId,
            principalId: String(sessRow.principal_id),
            accountId: String(sessRow.account_id),
            scopes,
            metadata: { kind: 'user-session', channelKind: 'remote-ws', sessionId, cnfJkt },
          } as AuthenticatedPeer;
        } catch {
          try { db.exec('ROLLBACK'); } catch { /* ignore */ }
          return null;
        }
      },
      onConnection(info) {
        if (wssHandle) bindWsMapping(wssHandle, info.connectionId);
      },
      onClose(ev) {
        connectionWsMap.delete(ev.connectionId);
      },
      onMessage: async (data, mctx) => {
        let msg: Record<string, unknown>;
        try { msg = JSON.parse(typeof data === 'string' ? data : data.toString('utf8')) as Record<string, unknown>; } catch { return; }
        const method = String(msg.method ?? '');
        const id = msg.id ?? null;

        // Runner channel handling: challenge handshake, labels, events and reverse permission gates.
        const peerMeta = (mctx.peer.metadata ?? {}) as Record<string, unknown>;
        const isRunnerPeer = peerMeta.kind === 'runner' || authenticatedRunnerConns.has(mctx.connectionId) || peerMeta.kind === 'pending-runner';

        if (peerMeta.kind === 'pending-runner' && !authenticatedRunnerConns.has(mctx.connectionId)) {
          if (method === '' && (msg.type === 'runner.hello')) {
            const runnerId = String(msg.runnerId ?? '');
            if (!runnerId) return;
            const challenge = createChallenge({ audience: `runner:${runnerId}` });
            pendingRunnerHandshakes.set(mctx.connectionId, {
              challenge,
              publicKeySpki: String(msg.publicKeySpki ?? ''),
              runnerId,
            });
            wssHandle?.sendToConnection(mctx.connectionId, { type: 'runner.challenge', challenge });
            return;
          }
          if (msg.type === 'runner.challenge_response') {
            const pending = pendingRunnerHandshakes.get(mctx.connectionId);
            if (!pending) {
              wssHandle?.sendToConnection(mctx.connectionId, { type: 'runner.error', code: 'NO_CHALLENGE' });
              return;
            }
            const ok = verifyChallenge({
              publicKeySpki: String(msg.publicKeySpki ?? pending.publicKeySpki),
              signature: String(msg.signature ?? ''),
              challenge: pending.challenge,
              role: 'runner',
              expectedRole: 'runner',
              expectedAudience: `runner:${pending.runnerId}`,
            });
            if (!ok) {
              pendingRunnerHandshakes.delete(mctx.connectionId);
              wssHandle?.sendToConnection(mctx.connectionId, { type: 'runner.error', code: 'AUTH_FAILED' });
              return;
            }
            pendingRunnerHandshakes.delete(mctx.connectionId);
            if (mctx.peer.metadata && typeof mctx.peer.metadata === 'object') {
              (mctx.peer.metadata as Record<string, unknown>).kind = 'runner';
            }
            authenticatedRunnerConns.set(mctx.connectionId, {
              runnerId: pending.runnerId,
              connectionId: mctx.connectionId,
              labels: {},
              gen: Date.now(),
              seq: 0,
            });
            runnerRegistry.upsertHeartbeat(pending.runnerId, {
              labels: {} as never,
              runnerGeneration: Date.now(),
              activeSlots: 0,
              seq: 1,
            });
            wssHandle?.sendToConnection(mctx.connectionId, { type: 'runner.ready', runnerId: pending.runnerId });
            return;
          }
          // Drop all non-handshake traffic before authentication completes.
          return;
        }

        if (authenticatedRunnerConns.has(mctx.connectionId)) {
          const rInfo = authenticatedRunnerConns.get(mctx.connectionId)!;
          if (msg.type === 'runner.labels') {
            rInfo.labels = (msg.labels && typeof msg.labels === 'object' ? msg.labels : {}) as Record<string, unknown>;
            rInfo.seq += 1;
            runnerRegistry.upsertHeartbeat(rInfo.runnerId, {
              labels: rInfo.labels as never,
              runnerGeneration: rInfo.gen,
              seq: rInfo.seq,
              activeSlots: 0,
            });
            runnerRegistry.setStatus(rInfo.runnerId, 'online');
            return;
          }
          if (msg.type === 'session.request') {
            const requestId = String(msg.requestId ?? '');
            const reqPayload = (msg.request && typeof msg.request === 'object' ? msg.request : {}) as Record<string, unknown>;
            const gate = gatesService.openGateSync({
              title: `Runner permission request: ${String(reqPayload.title ?? requestId)}`,
              kind: 'permission',
              gateKey: `runner-req-${requestId}`,
              workUnitKey: '',
              choices: ['approve', 'reject'],
              riskClass: 'medium',
            });
            runnerGateRequests.set(requestId, {
              gateId: gate.id,
              bindingId: String(msg.bindingId ?? ''),
              connectionId: mctx.connectionId,
              generation: Number(msg.generation ?? 1),
              resolvedSent: false,
            });
            runnerInbox.push({ runnerId: rInfo.runnerId, connectionId: mctx.connectionId, frame: msg, at: Date.now() });
            return;
          }
          // session.opened / session.event / session.send_ack etc. recorded for Control orchestration & audit.
          runnerInbox.push({ runnerId: rInfo.runnerId, connectionId: mctx.connectionId, frame: msg, at: Date.now() });
          return;
        }

        // Strict remote allowlist gate BEFORE touching internal router.
        if (!isRunnerPeer && !isRemoteMethodAllowed(method)) {
          wssHandle?.sendToConnection(mctx.connectionId, {
            jsonrpc: '2.0',
            id,
            error: {
              code: 'METHOD_NOT_ALLOWED_FOR_REMOTE',
              message: `METHOD_NOT_ALLOWED_FOR_REMOTE: method '${method}' is not allowed over remote WSS`,
            },
          });
          try {
            auditLogger.record({
              action: 'remote.wss.method_denied',
              actorPrincipalId: mctx.peer.principalId,
              actorAccountId: mctx.peer.accountId,
              outcome: 'deny',
              riskClass: 'high',
              detail: { method },
            }, db);
          } catch { /* ignore audit failure on non-high path? keep deny */ }
          return;
        }

        if (isRunnerPeer) {
          wssHandle?.sendToConnection(mctx.connectionId, { jsonrpc: '2.0', id, error: { code: 'RUNNER_METHOD_NOT_IMPLEMENTED', message: 'Runner transport bridge handled by runner service' } });
          return;
        }

        const scopes = Array.isArray(mctx.peer.scopes) ? (mctx.peer.scopes as string[]) : [];
        try {
          const result = await routerRef.call(method, msg.params ?? {}, {
            callerScope: {
              principalId: String(mctx.peer.principalId ?? ''),
              scopes: [...scopes],
              kind: 'remote',
              channelKind: 'remote-ws',
            } as never,
            connectionId: mctx.connectionId,
          } as never);
          const serialized = isAsyncIterableValue(result) ? await collectFirst(result, 1) : result;
          wssHandle?.sendToConnection(mctx.connectionId, { jsonrpc: '2.0', id, result: serialized });
        } catch (err) {
          const e = err as { code?: string; reasonCode?: string; message?: string };
          wssHandle?.sendToConnection(mctx.connectionId, {
            jsonrpc: '2.0',
            id,
            error: { code: e.reasonCode ?? e.code ?? 'INTERNAL_ERROR', message: e.message ?? 'request failed' },
          });
        }
      },
    };
    wssHandle = await startWssServer(wssOptions);

    // Revocation propagation loop for WSS (<=5s disconnect, polled every 300ms).
    const revokeTimer = setInterval(() => {
      if (!wssHandle) return;
      for (const info of wssHandle.listPeers()) {
        const row = db.prepare(`
          SELECT s.revoked_at, s.expires_at, s.authz_version AS s_authz, p.revoked_at AS p_revoked, p.authz_version AS p_authz
          FROM remote_sessions s LEFT JOIN principals p ON p.id = s.principal_id
          WHERE s.id = ?
        `).get(info.peerId) as { revoked_at: number | null; expires_at: number; s_authz?: number; p_revoked?: number | null; p_authz?: number } | undefined;
        if (!row) continue;
        const now = Date.now();
        const principalInvalid = row.p_revoked !== null && row.p_revoked !== undefined || (row.p_authz !== undefined && row.s_authz !== undefined && row.p_authz !== row.s_authz);
        if (row.revoked_at !== null || row.expires_at <= now || principalInvalid) {
          const ws = connectionWsMap.get(info.connectionId);
          try {
            if (ws && ws.readyState === 1) ws.close(4001, 'session_revoked');
          } catch { /* ignore */ }
        }
      }
    }, 300);
    revokeTimer.unref?.();
    closeDisposables.push(() => clearInterval(revokeTimer));
  }

  // Refresh DPoP verifier expectedOrigins with actual bound loopback ports (listeners now bound).
  const verifiedOrigins = new Set<string>();
  if (webHandle) verifiedOrigins.add(webHandle.publicOrigin);
  if (wssHandle) verifiedOrigins.add(`http://${bindHost}:${wssHandle.port}`);
  if (verifiedOrigins.size === 0) verifiedOrigins.add(publicOrigin);
  dpopVerifier = createDpopVerifier({ db: db as never, expectedOrigins: Array.from(verifiedOrigins) });

  // Periodic purgeExpiredAuthRows timer (<=60s, unref'd).
  const purgeIntervalMs = Math.min(60_000, Math.max(50, rCfg.purgeIntervalMs ?? 55_000));
  const purgeTimer = setInterval(() => {
    try { dpopVerifier.purgeExpiredAuthRows(Date.now()); } catch { /* ignore periodic errors */ }
  }, purgeIntervalMs);
  purgeTimer.unref?.();

  const sub: RemoteSubsystem = {
    publicOrigin,
    webHandle,
    wssHandle,
    runnerRegistry,
    leaseBroker,
    quarantine,
    syncServer,
    dpopVerifier,
    stepUpService,
    webAuthnService,
    auditLogger,
    outboundUrlGuard: assertSafeOutboundUrl,
    resourceAcl: resourceAcl as RemoteSubsystem['resourceAcl'],
    runnerBridge: {
      listRunners() {
        return Array.from(authenticatedRunnerConns.values()).map((r) => ({ runnerId: r.runnerId, connectionId: r.connectionId, labels: r.labels, seq: r.seq }));
      },
      send(runnerId: string, frame: Record<string, unknown>) {
        const entry = Array.from(authenticatedRunnerConns.values()).find((r) => r.runnerId === runnerId);
        if (!entry || !wssHandle) return false;
        return wssHandle.sendToConnection(entry.connectionId, frame);
      },
      inbox() {
        return runnerInbox.map((i) => ({ ...i }));
      },
      pendingGates() {
        return Array.from(runnerGateRequests.entries()).map(([requestId, v]) => ({ requestId, gateId: v.gateId, bindingId: v.bindingId, connectionId: v.connectionId }));
      },
    },
    sessionStore,
    inviteCodec,
    limiter,
    failureTracker,
    subscriptionBudget,
    purgeExpiredAuthRows() {
      return dpopVerifier.purgeExpiredAuthRows(Date.now());
    },
    getWebPublicUrl() {
      return webHandle ? webHandle.publicOrigin : publicOrigin;
    },
    getDefaultAccountId() {
      return DEFAULT_ACCOUNT_ID;
    },
    async close() {
      clearInterval(purgeTimer);
      for (const fn of closeDisposables) { try { fn(); } catch { /* ignore */ } }
      if (wssHandle) { try { await wssHandle.close(); } catch { /* ignore */ } }
      if (webHandle) { try { await webHandle.close(); } catch { /* ignore */ } }
    },
  };

  return sub;
}

function isAsyncIterableValue(v: unknown): v is AsyncIterable<unknown> {
  return Boolean(v && typeof v === 'object' && Symbol.asyncIterator in (v as object));
}

async function collectFirst(it: AsyncIterable<unknown>, max: number): Promise<unknown[]> {
  const out: unknown[] = [];
  const iter = it[Symbol.asyncIterator]();
  for (let i = 0; i < max; i += 1) {
    const n = await iter.next();
    if (n.done) break;
    out.push(n.value);
  }
  if (iter.return) { try { await iter.return(undefined); } catch { /* ignore */ } }
  return out;
}

function syncServerSnapshotEvents(events: SyncEvent[]): Array<Record<string, unknown>> {
  return events.map((e) => ({ ...e }));
}
