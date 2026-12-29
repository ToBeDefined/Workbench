import crypto from 'node:crypto';
import type http from 'node:http';
import { z } from 'zod';
import { hasRemoteScope } from '@wb/contracts/control/remote';
import { sha256Hex } from '@wb/web-server/auth';
import { HttpError } from './router.js';
import { SessionManager, type SessionRecord } from './session.js';

export type AuditSink = ((entry: Record<string, unknown>) => void) | { log?(e: Record<string, unknown>): void; record?(e: Record<string, unknown>): void; write?(e: Record<string, unknown>): void };

export function writeAudit(sink: AuditSink | undefined, entry: Record<string, unknown>): void {
  if (!sink) return;
  const enriched = { risk_class: entry.riskClass ?? entry.risk_class ?? 'low', at: Date.now(), ...entry };
  if (typeof sink === 'function') { sink(enriched); return; }
  if (typeof sink.log === 'function') { sink.log(enriched); return; }
  if (typeof sink.record === 'function') { sink.record(enriched); return; }
  if (typeof sink.write === 'function') sink.write(enriched);
}

export interface AuthVerifierPort {
  verifyDpop(input: {
    proofJwt: string;
    method: string;
    url: string;
    accessToken?: string;
    cnfJkt?: string | null;
    expectedJkt?: string | null;
    expectedOrigin?: string;
  }): Promise<{ jkt: string }> | { jkt: string };
  assertStepUp(input: { session: unknown; actionKey: string; resourceRisk: string }): Promise<void> | void;
}

export interface ResourceAclPort {
  getOwner?: ((input: { kind: string; resourceId: string }) => string | null | undefined | Promise<string | null | undefined>) | ((kind: string, resourceId: string) => string | null | undefined | Promise<string | null | undefined>);
  resolveOwner?: (input: { kind: string; resourceId: string }) => string | null | undefined | Promise<string | null | undefined>;
  hasGrant?: (input: { accountId: string; principalId: string; kind: string; resourceId: string; action?: string; scopes?: string[] }) => boolean | Promise<boolean>;
  checkGrant?: (input: { accountId: string; principalId: string; kind: string; resourceId: string; action?: string; scopes?: string[] }) => boolean | Promise<boolean>;
  canAccess?: (input: { accountId: string; principalId: string; kind: string; resourceId: string; action?: string; scopes?: string[] }) => boolean | Promise<boolean>;
}

export interface GateServicePort {
  listGates?: ((input: { accountId: string; principalId: string; scopes: string[] }) => unknown | Promise<unknown>) | (() => unknown);
  getGate?: (gateId: string) => unknown | Promise<unknown>;
  getGateRisk?: (gateId: string) => string | { riskClass?: string; riskLevel?: string } | null | undefined | Promise<string | { riskClass?: string; riskLevel?: string } | null | undefined>;
  resolveGate: (input: { gateId: string; choice: string; note?: string; actorPrincipalId: string; idempotencyKey: string; expectedRevision?: number }) => unknown | Promise<unknown>;
}

export type TaskQueryPort = {
  listTasks: (input: { accountId: string; principalId?: string; scopes?: string[] }) => unknown | Promise<unknown>;
} | ((input: { accountId: string; principalId?: string; scopes?: string[] }) => unknown | Promise<unknown>);

export type TaskSubmitPort = {
  submitTask: (input: Record<string, unknown>) => unknown | Promise<unknown>;
} | ((input: Record<string, unknown>) => unknown | Promise<unknown>);

export type EvidenceQueryPort = {
  listEvidence: (input: { taskId: string; accountId: string }) => unknown | Promise<unknown>;
} | ((input: { taskId: string; accountId: string }) => unknown | Promise<unknown>);

export interface RemoteStreamItem {
  id?: string;
  event?: string;
  type?: string;
  data: unknown;
  accountId?: string;
}

export interface RemoteEventStreamPort {
  subscribe(input: { accountId: string; principalId: string; scopes: string[]; cursor?: string }): AsyncIterable<RemoteStreamItem> | Promise<AsyncIterable<RemoteStreamItem>>;
}

export interface SecurityOpsPort {
  mintWsTicket?: (input: { session: SessionRecord }) => Promise<unknown> | unknown;
  stepUpChallenge?: (input: { session: SessionRecord }) => Promise<unknown> | unknown;
  stepUpVerify?: (input: { session: SessionRecord; body: unknown }) => Promise<unknown> | unknown;
  webauthnRegisterOptions?: (input: { session: SessionRecord }) => Promise<unknown> | unknown;
  webauthnRegisterVerify?: (input: { session: SessionRecord; body: unknown }) => Promise<unknown> | unknown;
}

export interface BudgetGuardLike {
  allowSubscription?: (input: { accountId: string; sessionId: string }) => boolean | Promise<boolean>;
  onSubscriptionOpen?: (input: { accountId: string; sessionId: string }) => void;
  onSubscriptionClose?: (input: { accountId: string; sessionId: string }) => void;
}

export interface RemoteHandlersContext {
  sessionManager: SessionManager;
  gateService: GateServicePort;
  taskQuery: TaskQueryPort;
  taskSubmit: TaskSubmitPort;
  evidenceQuery: EvidenceQueryPort;
  eventStream: RemoteEventStreamPort;
  resourceAcl: ResourceAclPort;
  authVerifierPort: AuthVerifierPort;
  securityOps?: SecurityOpsPort | undefined;
  auditLogger?: AuditSink | undefined;
  budget?: BudgetGuardLike | undefined;
  expectedOrigin: string;
  serverBudgetCeiling: { maxCostUsd: number; maxTurns: number; timeoutMs: number };
  allowedProjectRefs: string[];
  sseKeepaliveMs: number;
  sseRevokeCheckMs: number;
  maxSseBufferedBytes: number;
}

export interface HandlerContext {
  req: http.IncomingMessage;
  res: http.ServerResponse;
  params: Record<string, string>;
  body: unknown;
  session: SessionRecord | null;
  rawSessionToken: string | null;
  url: URL;
}

export interface HandlerResponse {
  status?: number;
  body?: unknown;
  headers?: Record<string, string | string[]>;
  handledRaw?: boolean;
}

const GATE_DTO_KEYS = ['id', 'gateId', 'title', 'summary', 'status', 'state', 'riskClass', 'riskLevel', 'revision', 'createdAt', 'updatedAt', 'kind', 'actionKind'] as const;
const TASK_DTO_KEYS = ['id', 'taskId', 'title', 'goal', 'status', 'state', 'createdAt', 'updatedAt', 'projectRef', 'cwdRef', 'maxCostUsd', 'maxTurns'] as const;

export function projectDto(obj: unknown, keys: readonly string[]): Record<string, unknown> {
  if (!obj || typeof obj !== 'object') return {};
  const src = obj as Record<string, unknown>;
  const out: Record<string, unknown> = {};
  for (const k of keys) {
    if (src[k] !== undefined) out[k] = src[k];
  }
  if (out.id === undefined && src.gateId !== undefined) out.id = src.gateId;
  if (out.id === undefined && src.taskId !== undefined) out.id = src.taskId;
  if (out.status === undefined && src.state !== undefined) out.status = src.state;
  return out;
}

function extractArray(data: unknown, keys: string[]): unknown[] {
  if (Array.isArray(data)) return data;
  if (data && typeof data === 'object') {
    const r = data as Record<string, unknown>;
    for (const k of keys) if (Array.isArray(r[k])) return r[k] as unknown[];
  }
  return [];
}

function idOf(obj: unknown, fallback: string): string {
  if (obj && typeof obj === 'object') {
    const r = obj as Record<string, unknown>;
    const v = r.id ?? r.gateId ?? r.taskId;
    if (v !== undefined && v !== null) return String(v);
  }
  return fallback;
}

export function requireScope(session: SessionRecord | null, scope: string): SessionRecord {
  if (!session) throw new HttpError(401, 'UNAUTHORIZED', 'Authentication required');
  if (!hasRemoteScope(session.scopes, scope)) {
    throw new HttpError(403, 'POLICY_DENIED', `Missing required scope: ${scope}`);
  }
  return session;
}

async function callMaybeAsync<T>(v: T | Promise<T>): Promise<T> {
  return await v;
}

export function createRemoteHandlers(ctx: RemoteHandlersContext) {
  const idempotencyLedger = new Map<string, { choice: string; status: number; body: unknown }>();

  function auditDeny(reason: string, session: SessionRecord | null, extra: Record<string, unknown> = {}) {
    writeAudit(ctx.auditLogger, {
      outcome: 'deny',
      riskClass: 'medium',
      risk_class: 'medium',
      reason,
      principalId: session?.principalId ?? null,
      accountId: session?.accountId ?? null,
      ...extra,
    });
  }

  function notFound(): never {
    throw new HttpError(404, 'NOT_FOUND', 'Not Found');
  }

  async function queryOwner(kind: string, resourceId: string): Promise<{ ownerKnown: boolean; owner: string | null; aclProvided: boolean }> {
    const acl = ctx.resourceAcl;
    if (acl.getOwner) {
      const fn = acl.getOwner as (...a: unknown[]) => unknown;
      const res = fn.length >= 2 ? await callMaybeAsync(fn(kind, resourceId) as Promise<string | null | undefined> | string | null | undefined) : await callMaybeAsync(fn({ kind, resourceId }) as Promise<string | null | undefined> | string | null | undefined);
      return { ownerKnown: res !== undefined, owner: res ?? null, aclProvided: true };
    }
    if (acl.resolveOwner) {
      const res = await acl.resolveOwner({ kind, resourceId });
      return { ownerKnown: res !== undefined, owner: res ?? null, aclProvided: true };
    }
    return { ownerKnown: false, owner: null, aclProvided: false };
  }

  async function checkGrantOrAccess(input: { session: SessionRecord; kind: string; resourceId: string; action: string; scopes: string[] }): Promise<boolean> {
    const acl = ctx.resourceAcl;
    const grantFn = acl.hasGrant ?? acl.checkGrant;
    const payload = {
      accountId: input.session.accountId,
      principalId: input.session.principalId,
      kind: input.kind,
      resourceId: input.resourceId,
      action: input.action,
      scopes: input.scopes,
    };
    if (grantFn) return Boolean(await grantFn(payload));
    if (acl.canAccess) return Boolean(await acl.canAccess(payload));
    return false;
  }

  /**
   * BOLA gate returning 404 indistinguishable from non-existent resources on any cross-account / missing / unowned access.
   */
  async function assertBolaVisible(session: SessionRecord, kind: string, resourceId: string, action: string, scopes: string[], resourceObj?: unknown): Promise<void> {
    const { ownerKnown, owner } = await queryOwner(kind, resourceId);
    const effectiveOwner = ownerKnown
      ? owner
      : (resourceObj && typeof resourceObj === 'object' ? ((resourceObj as Record<string, unknown>).ownerAccountId ?? (resourceObj as Record<string, unknown>).account_id ?? (resourceObj as Record<string, unknown>).accountId) as string | undefined ?? null : null);

    if (ownerKnown && (owner === null || owner === '')) {
      // Unowned resource: remote session must NEVER trigger lazy claim, must see 404.
      auditDeny('unowned_resource_remote_access', session, { resourceKind: kind, resourceId });
      notFound();
    }

    if (effectiveOwner !== null && effectiveOwner !== undefined) {
      if (effectiveOwner === session.accountId) return;
      const granted = await checkGrantOrAccess({ session, kind, resourceId, action, scopes });
      if (granted) return;
      auditDeny('bola_cross_account_deny', session, { resourceKind: kind, resourceId, targetOwner: effectiveOwner });
      notFound();
    }

    if (!ownerKnown && ctx.resourceAcl.canAccess) {
      const ok = await checkGrantOrAccess({ session, kind, resourceId, action, scopes });
      if (ok) return;
      auditDeny('bola_acl_deny', session, { resourceKind: kind, resourceId });
      notFound();
    }
  }

  async function getGateOrNull(gateId: string): Promise<Record<string, unknown> | null> {
    if (!ctx.gateService.getGate) return null;
    const g = await ctx.gateService.getGate(gateId);
    if (!g || typeof g !== 'object') return null;
    return g as Record<string, unknown>;
  }

  const handlers: Record<string, (hctx: HandlerContext) => Promise<HandlerResponse>> = {
    async exchange(hctx) {
      const { session, csrfToken, cookie } = await ctx.sessionManager.exchangeInvite(hctx.body, {
        ip: hctx.req.socket.remoteAddress,
      });
      return {
        status: 200,
        body: {
          principalId: session.principalId,
          accountId: session.accountId,
          scopes: session.scopes,
          csrfToken,
          expiresAt: session.expiresAt,
          idleExpiresAt: session.idleExpiresAt,
        },
        headers: { 'Set-Cookie': cookie },
      };
    },

    async gates(hctx) {
      const session = requireScope(hctx.session, 'gate:read');
      const raw = typeof ctx.gateService.listGates === 'function'
        ? await ctx.gateService.listGates({ accountId: session.accountId, principalId: session.principalId, scopes: session.scopes })
        : [];
      const list = extractArray(raw, ['gates', 'items', 'data']);
      const visible: unknown[] = [];
      for (const item of list) {
        const gid = idOf(item, '');
        const owner = item && typeof item === 'object' ? ((item as Record<string, unknown>).ownerAccountId ?? (item as Record<string, unknown>).accountId ?? (item as Record<string, unknown>).account_id) as string | undefined : undefined;
        if (owner !== undefined && owner !== session.accountId) continue;
        if (gid) {
          try { await assertBolaVisible(session, 'gate', gid, 'read', ['gate:read'], item); } catch { continue; }
        }
        visible.push(projectDto(item, GATE_DTO_KEYS));
      }
      return { status: 200, body: { gates: visible } };
    },

    async gateResolve(hctx) {
      const session = hctx.session;
      if (!session) throw new HttpError(401, 'UNAUTHORIZED', 'Authentication required');
      const gateId = String(hctx.params.id ?? '');

      const body = z.object({
        choice: z.string().min(1).max(64),
        note: z.string().max(4000).optional(),
        expectedRevision: z.number().int().optional(),
      }).strict().parse(hctx.body ?? {});

      // BOLA first (cross-account returns 404 indistinguishable from nonexistent).
      const gateObj = await getGateOrNull(gateId);
      if (!gateObj && ctx.gateService.getGate) notFound();
      await assertBolaVisible(session, 'gate', gateId, 'resolve', ['gate:resolve'], gateObj);

      // Risk-based dynamic scope (ABAC).
      let risk = 'low';
      if (gateObj) risk = String(gateObj.riskClass ?? gateObj.riskLevel ?? 'low').toLowerCase();
      if (ctx.gateService.getGateRisk) {
        const r = await ctx.gateService.getGateRisk(gateId);
        if (typeof r === 'string') risk = r.toLowerCase();
        else if (r && typeof r === 'object') risk = String(r.riskClass ?? r.riskLevel ?? risk).toLowerCase();
      }
      if (risk === 'high') {
        requireScope(session, 'gate:resolve:high');
        try {
          await ctx.authVerifierPort.assertStepUp({ session, actionKey: `gate.resolve:${gateId}`, resourceRisk: 'high' });
        } catch (err) {
          auditDeny('step_up_denied_high_risk_gate', session, { gateId });
          throw new HttpError(403, 'STEP_UP_REQUIRED', err instanceof Error ? 'Step-up verification required or failed' : 'Step-up required');
        }
      } else {
        requireScope(session, 'gate:resolve');
      }

      const rawIdemKey = String(hctx.req.headers['idempotency-key'] ?? '');
      const scopedIdemKey = sha256Hex(`${session.principalId}:${rawIdemKey}`);
      const existing = idempotencyLedger.get(scopedIdemKey);
      if (existing) {
        if (existing.choice !== body.choice) {
          throw new HttpError(409, 'GATE_ALREADY_RESOLVED', 'Gate already resolved with a different choice');
        }
        return { status: existing.status, body: existing.body };
      }

      try {
        const result = await ctx.gateService.resolveGate({
          gateId,
          choice: body.choice,
          ...(body.note !== undefined ? { note: body.note } : {}),
          actorPrincipalId: session.principalId,
          idempotencyKey: scopedIdemKey,
          ...(body.expectedRevision !== undefined ? { expectedRevision: body.expectedRevision } : {}),
        });

        const resBody = result && typeof result === 'object'
          ? ((result as Record<string, unknown>).gate
            ? { ok: true, gate: projectDto((result as Record<string, unknown>).gate, GATE_DTO_KEYS), ...(typeof (result as Record<string, unknown>).status === 'string' ? { status: (result as Record<string, unknown>).status } : {}) }
            : { ok: true, gate: projectDto(result, GATE_DTO_KEYS), ...((result as Record<string, unknown>).status ? { status: (result as Record<string, unknown>).status } : {}) })
          : { ok: true, status: 'resolved' };

        idempotencyLedger.set(scopedIdemKey, { choice: body.choice, status: 200, body: resBody });
        writeAudit(ctx.auditLogger, { action: 'gate.resolve', outcome: 'allow', riskClass: risk, risk_class: risk, principalId: session.principalId, gateId, choice: body.choice });
        return { status: 200, body: resBody };
      } catch (err) {
        const e = err as { status?: number; code?: string; message?: string };
        if (e && (e.status === 409 || e.code === 'GATE_ALREADY_RESOLVED')) {
          throw new HttpError(409, 'GATE_ALREADY_RESOLVED', 'Gate already resolved');
        }
        throw err;
      }
    },

    async tasks(hctx) {
      const session = requireScope(hctx.session, 'task:read');
      const fn = typeof ctx.taskQuery === 'function' ? ctx.taskQuery : ctx.taskQuery.listTasks.bind(ctx.taskQuery);
      const raw = await fn({ accountId: session.accountId, principalId: session.principalId, scopes: session.scopes });
      const list = extractArray(raw, ['tasks', 'items', 'data']);
      const visible: unknown[] = [];
      for (const item of list) {
        const owner = item && typeof item === 'object' ? ((item as Record<string, unknown>).ownerAccountId ?? (item as Record<string, unknown>).accountId ?? (item as Record<string, unknown>).account_id) as string | undefined : undefined;
        if (owner !== undefined && owner !== session.accountId) continue;
        const tid = idOf(item, '');
        if (tid) {
          try { await assertBolaVisible(session, 'task', tid, 'read', ['task:read'], item); } catch { continue; }
        }
        visible.push(projectDto(item, TASK_DTO_KEYS));
      }
      return { status: 200, body: { tasks: visible } };
    },

    async taskCreate(hctx) {
      const session = requireScope(hctx.session, 'task:submit');
      const body = z.object({
        goal: z.string().min(1).max(32_000).optional(),
        title: z.string().min(1).max(1000).optional(),
        prompt: z.string().min(1).max(32_000).optional(),
        cwdRef: z.string().min(1).max(128).optional(),
        projectRef: z.string().min(1).max(128).optional(),
        maxCostUsd: z.number().positive().max(1_000_000).optional(),
        budget: z.number().positive().max(1_000_000).optional(),
        maxTurns: z.number().int().positive().max(100_000).optional(),
        timeoutMs: z.number().int().positive().max(86_400_000).optional(),
      }).strict().refine((b) => Boolean(b.goal || b.prompt || b.title), { message: 'goal or prompt is required' }).parse(hctx.body ?? {});

      const requestedRef = body.cwdRef ?? body.projectRef;
      if (requestedRef && ctx.allowedProjectRefs.length > 0 && !ctx.allowedProjectRefs.includes(requestedRef)) {
        throw new HttpError(400, 'PROJECT_REF_NOT_ALLOWED', `Project reference '${requestedRef}' is not in allowedProjectRefs`);
      }

      const ceiling = ctx.serverBudgetCeiling;
      const clamped: string[] = [];
      const reqCost = body.maxCostUsd ?? body.budget;
      const effectiveCost = reqCost !== undefined ? Math.min(reqCost, ceiling.maxCostUsd) : ceiling.maxCostUsd;
      if (reqCost !== undefined && reqCost > ceiling.maxCostUsd) clamped.push('maxCostUsd');
      const effectiveTurns = body.maxTurns !== undefined ? Math.min(body.maxTurns, ceiling.maxTurns) : ceiling.maxTurns;
      if (body.maxTurns !== undefined && body.maxTurns > ceiling.maxTurns) clamped.push('maxTurns');
      const effectiveTimeout = body.timeoutMs !== undefined ? Math.min(body.timeoutMs, ceiling.timeoutMs) : ceiling.timeoutMs;
      if (body.timeoutMs !== undefined && body.timeoutMs > ceiling.timeoutMs) clamped.push('timeoutMs');

      const submitFn = typeof ctx.taskSubmit === 'function' ? ctx.taskSubmit : ctx.taskSubmit.submitTask.bind(ctx.taskSubmit);
      const result = await submitFn({
        ...(body.goal !== undefined ? { goal: body.goal } : {}),
        ...(body.title !== undefined ? { title: body.title } : {}),
        ...(body.prompt !== undefined ? { prompt: body.prompt } : {}),
        ...(requestedRef !== undefined ? { cwdRef: requestedRef, projectRef: requestedRef } : {}),
        maxCostUsd: effectiveCost,
        maxTurns: effectiveTurns,
        timeoutMs: effectiveTimeout,
        accountId: session.accountId,
        principalId: session.principalId,
      });

      writeAudit(ctx.auditLogger, { action: 'task.submit', outcome: 'allow', riskClass: 'low', risk_class: 'low', principalId: session.principalId, clamped });

      if (result && typeof result === 'object' && (result as Record<string, unknown>).task) {
        const task = (result as Record<string, unknown>).task;
        return { status: 200, body: { task: projectDto(task, TASK_DTO_KEYS), clamped, budget: { maxCostUsd: effectiveCost, maxTurns: effectiveTurns, timeoutMs: effectiveTimeout } } };
      }
      return { status: 200, body: { task: projectDto(result, TASK_DTO_KEYS), clamped, budget: { maxCostUsd: effectiveCost, maxTurns: effectiveTurns, timeoutMs: effectiveTimeout } } };
    },

    async taskEvidence(hctx) {
      const session = requireScope(hctx.session, 'evidence:read');
      const taskId = String(hctx.params.id ?? '');

      // Task BOLA visibility check.
      const aclInfo = await queryOwner('task', taskId);
      const evidenceInfo = await queryOwner('evidence', taskId);
      const fn = typeof ctx.evidenceQuery === 'function' ? ctx.evidenceQuery : ctx.evidenceQuery.listEvidence.bind(ctx.evidenceQuery);

      if (aclInfo.ownerKnown && (aclInfo.owner === null || aclInfo.owner !== session.accountId)) {
        await assertBolaVisible(session, 'task', taskId, 'evidence', ['evidence:read']);
      } else if (evidenceInfo.ownerKnown) {
        await assertBolaVisible(session, 'evidence', taskId, 'evidence', ['evidence:read']);
      }

      const raw = await fn({ taskId, accountId: session.accountId });
      if (raw === null || raw === undefined) notFound();
      const list = extractArray(raw, ['evidence', 'items', 'data']);
      const projected = list.map((item) => projectDto(item, ['id', 'evidenceId', 'kind', 'type', 'name', 'title', 'url', 'href', 'summary', 'text', 'imageUrl', 'createdAt', 'sha256', 'sizeBytes']));
      return { status: 200, body: { evidence: projected, items: projected } };
    },

    // ---------------- 7 SECURITY ROUTES ----------------
    async wsTicket(hctx) {
      const session = requireScope(hctx.session, 'task:read');
      if (ctx.securityOps?.mintWsTicket) {
        return { status: 200, body: await ctx.securityOps.mintWsTicket({ session }) as Record<string, unknown> };
      }
      const ticket = crypto.randomBytes(24).toString('base64url');
      return { status: 200, body: { ticket, expiresAt: Date.now() + 30_000 } };
    },

    async stepUpChallenge(hctx) {
      if (!hctx.session) throw new HttpError(401, 'UNAUTHORIZED', 'Authentication required');
      const s = hctx.session;
      if (ctx.securityOps?.stepUpChallenge) return { status: 200, body: await ctx.securityOps.stepUpChallenge({ session: s }) as Record<string, unknown> };
      return { status: 200, body: { challenge: crypto.randomBytes(32).toString('base64url'), userVerification: 'required' } };
    },

    async stepUpVerify(hctx) {
      const s = hctx.session!;
      if (ctx.securityOps?.stepUpVerify) return { status: 200, body: await ctx.securityOps.stepUpVerify({ session: s, body: hctx.body }) as Record<string, unknown> };
      return { status: 200, body: { ok: true } };
    },

    async webauthnRegisterOptions(hctx) {
      const s = hctx.session!;
      await assertCanEnrollPasskey(s);
      if (ctx.securityOps?.webauthnRegisterOptions) return { status: 200, body: await ctx.securityOps.webauthnRegisterOptions({ session: s }) as Record<string, unknown> };
      return { status: 200, body: { challenge: crypto.randomBytes(32).toString('base64url'), rp: { id: new URL(ctx.expectedOrigin).hostname } } };
    },

    async webauthnRegisterVerify(hctx) {
      const s = hctx.session!;
      await assertCanEnrollPasskey(s);
      if (ctx.securityOps?.webauthnRegisterVerify) return { status: 200, body: await ctx.securityOps.webauthnRegisterVerify({ session: s, body: hctx.body }) as Record<string, unknown> };
      return { status: 200, body: { ok: true } };
    },

    async sessions(hctx) {
      const s = hctx.session!;
      const list = await ctx.sessionManager.listOwnSessions(s.principalId);
      const sessions = list.map((raw) => {
        const r = raw as Record<string, unknown>;
        return {
          sessionId: String(r.sessionId ?? r.session_id ?? r.id ?? ''),
          createdAt: r.createdAt ?? r.created_at ?? null,
          expiresAt: r.expiresAt ?? r.expires_at ?? null,
          revokedAt: r.revokedAt ?? r.revoked_at ?? null,
          isCurrent: String(r.sessionId ?? r.session_id ?? r.id ?? '') === s.sessionId,
        };
      });
      return { status: 200, body: { sessions } };
    },

    async sessionRevoke(hctx) {
      const s = hctx.session!;
      const targetId = String(hctx.params.id ?? '');
      let targetSessionId: string | null = null;
      if (s.sessionId === targetId) {
        targetSessionId = s.sessionId;
      } else if (ctx.sessionManager.store.getSessionById) {
        const row = await ctx.sessionManager.findSessionById(targetId);
        if (row && row.principalId === s.principalId) targetSessionId = row.sessionId;
      } else {
        const own = await ctx.sessionManager.listOwnSessions(s.principalId);
        const found = own.find((r) => String(r.sessionId ?? r.session_id ?? r.id) === targetId);
        if (found) targetSessionId = targetId;
      }
      if (!targetSessionId) notFound();
      await ctx.sessionManager.revokeSession(targetSessionId!);
      return { status: 200, body: { ok: true, revoked: true } };
    },

    // ---------------- SSE ----------------
    async events(hctx): Promise<HandlerResponse> {
      const session = requireScope(hctx.session, 'task:read');
      const query = hctx.url.searchParams;
      if (query.has('token') || query.has('sessionToken') || query.has('ticket')) {
        throw new HttpError(400, 'TOKEN_IN_QUERY_FORBIDDEN', 'Session tokens and tickets are forbidden in SSE query string');
      }

      if (ctx.budget?.allowSubscription && !(await ctx.budget.allowSubscription({ accountId: session.accountId, sessionId: session.sessionId }))) {
        throw new HttpError(429, 'SUBSCRIPTION_BUDGET_EXCEEDED', 'Subscription budget exceeded');
      }

      const lastEventId = String(hctx.req.headers['last-event-id'] ?? query.get('cursor') ?? '');
      const res = hctx.res;
      const req = hctx.req;
      ctx.budget?.onSubscriptionOpen?.({ accountId: session.accountId, sessionId: session.sessionId });

      res.writeHead(200, {
        'Content-Type': 'text/event-stream; charset=utf-8',
        'Cache-Control': 'no-store',
        'Connection': 'keep-alive',
        'Content-Security-Policy': "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'",
        'X-Frame-Options': 'DENY',
        'X-Content-Type-Options': 'nosniff',
        'Referrer-Policy': 'no-referrer',
        'Cross-Origin-Opener-Policy': 'same-origin',
      });
      res.write(': connected\n\n');

      let closed = false;
      let iterator: AsyncIterator<RemoteStreamItem> | undefined;
      const closeStream = (sendRevokedFrame = false) => {
        if (closed) return;
        closed = true;
        clearInterval(keepaliveTimer);
        clearInterval(revokeTimer);
        try {
          if (sendRevokedFrame && !res.writableEnded) {
            res.write(`event: session.revoked\ndata: ${JSON.stringify({ type: 'session.revoked' })}\n\n`);
          }
          if (!res.writableEnded) res.end();
        } catch { /* ignore */ }
        ctx.budget?.onSubscriptionClose?.({ accountId: session.accountId, sessionId: session.sessionId });
        if (iterator && typeof iterator.return === 'function') void iterator.return().catch(() => undefined);
      };

      const unsubRevoke = ctx.sessionManager.onRevoke((revokedSessionId) => {
        if (revokedSessionId === session.sessionId) closeStream(true);
      });

      const keepaliveTimer = setInterval(() => {
        if (closed || res.writableEnded) return;
        if (res.writableLength > ctx.maxSseBufferedBytes) {
          closeStream(false);
          return;
        }
        try { res.write(': keepalive\n\n'); } catch { closeStream(false); }
      }, ctx.sseKeepaliveMs);
      keepaliveTimer.unref?.();

      const revokeTimer = setInterval(() => {
        if (closed) return;
        void ctx.sessionManager.isSessionUsableNow(session).then((ok) => {
          if (!ok) closeStream(true);
        }).catch(() => closeStream(true));
      }, ctx.sseRevokeCheckMs);
      revokeTimer.unref?.();

      req.on('close', () => { closeStream(false); unsubRevoke(); });
      res.on('close', () => { closeStream(false); unsubRevoke(); });

      const subInput = { accountId: session.accountId, principalId: session.principalId, scopes: session.scopes, ...(lastEventId ? { cursor: lastEventId } : {}) };
      const iterable = await ctx.eventStream.subscribe(subInput);
      iterator = iterable[Symbol.asyncIterator]();

      // Consume loop in background (not awaited by handler return).
      void (async () => {
        try {
          for (;;) {
            if (closed) break;
            const next = await iterator.next();
            if (next.done) break;
            if (closed || res.writableEnded) break;
            const item = next.value;
            const dataAccountId = (item.data && typeof item.data === 'object' ? (item.data as Record<string, unknown>).accountId : undefined) ?? item.accountId;
            if (dataAccountId && dataAccountId !== session.accountId) continue; // strict account stream filter

            const idLine = item.id !== undefined ? `id: ${String(item.id).replace(/[\r\n]/g, '')}\n` : '';
            const evName = String(item.event ?? item.type ?? 'message').replace(/[\r\n]/g, '');
            const payload = JSON.stringify(item.data ?? item).replace(/\n/g, '\\n');
            res.write(`${idLine}event: ${evName}\ndata: ${payload}\n\n`);
          }
          closeStream(false);
        } catch {
          closeStream(false);
        }
      })();

      return { handledRaw: true };
    },
  };

  async function assertCanEnrollPasskey(s: SessionRecord): Promise<void> {
    const now = Date.now();
    const lastStep = s.lastStepUpAt ?? s.last_step_up_at ?? null;
    const recent = lastStep !== null && now - lastStep >= -30_000 && now - lastStep <= 5 * 60_000;
    if (!recent) {
      throw new HttpError(403, 'STEP_UP_REQUIRED', 'Passkey registration requires recent Passkey UV step-up within 5 minutes');
    }
  }

  return handlers;
}
