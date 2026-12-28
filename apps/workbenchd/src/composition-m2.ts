import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import { PolicyRequestSchema, type PolicyDecision, type PolicyRequest } from '@wb/contracts/policy';
import type { DriverHostRequest, PermissionOrUserResponse } from '@wb/contracts/agent';
import type { GateUpdatedEvent } from '@wb/contracts/control/gates';
import { GatesService, type OpenGateSpec, type ResolveGateInput } from '@wb/orchestration/gates-service';
import { ApprovalBroker, type ApprovalDeliveryNotice, type ApprovalOutcome } from '@wb/orchestration/approvals';
import { AttentionBridge } from '@wb/orchestration/attention-bridge';
import type { ExternalNotifyIntent } from '@wb/orchestration/status-reporter';
import type { SessionService } from '@wb/orchestration/session-service';
import type { PolicyEngine } from '@wb/policy/engine';
import { selectAllowOnceOptionId, selectRejectOnceOptionId } from '@wb/policy/approval-policy';
import { PolicyHookServer, type PolicyHookAuditEntry } from '@wb/runtime-omp/policy-hook-server';
import { applyPolicyHookToDriverOptions, buildPolicyHookLaunchConfig, type PolicyHookLaunchConfig } from '@wb/runtime-omp/hook-config';
import { HostCallRouter, type HostCallRouterOptions } from '@wb/runtime-omp/host-calls';
import { FacadePermissionRouter, type PermissionRequestInput as FacadePermissionInput, type PolicyEvaluatorInput } from '@wb/acp-facade/permissions';
import { startApprovalWebServer, type ApprovalWebServerHandle } from '@wb/web-server/server';
import { TokenExchangeStore } from '@wb/web-server/auth';
import type { WorkbenchDb } from '@wb/storage/db';
import type { DaemonConfig } from './config.js';
import { createBridgeCoreService } from './routes/bridge.js';

export interface M2ServicesOptions {
  db: WorkbenchDb;
  config: DaemonConfig;
  policyEngine: PolicyEngine;
  sessionService?: SessionService | undefined;
  autoApprovePermissions?: boolean | undefined;
  policyHookSocketPath?: string | undefined;
  disablePolicyHook?: boolean | undefined;
}

export interface StartWebApprovalInput {
  bind?: string | undefined;
  port?: number | undefined;
  publicOrigin?: string | undefined;
  staticDir?: string | undefined;
}

export interface M2Services {
  policyEngine: PolicyEngine;
  gatesService: GatesService;
  approvalBroker: ApprovalBroker;
  permissionRouter: FacadePermissionRouter;
  attentionBridge: AttentionBridge;
  policyHookServer: PolicyHookServer | null;
  policyHookSocketPath: string | null;
  policyHookNonce: string | null;
  policyHookLaunch: PolicyHookLaunchConfig | null;
  bridgeCore: ReturnType<typeof createBridgeCoreService>;
  m2OwnedGateIds: Set<string>;
  isM2ManagedGate(gateId: string): boolean;
  webTokenStore: TokenExchangeStore;
  webApproval: ApprovalWebServerHandle | null;

  evaluatePolicy(req: PolicyRequest): PolicyDecision;
  handleDriverRequest(
    info: { threadId: string; bindingId: string; driverKind: string },
    req: DriverHostRequest
  ): Promise<PermissionOrUserResponse>;
  handleFacadePermission(input: FacadePermissionInput): Promise<{ outcome: 'selected'; optionId: string } | { outcome: 'cancelled' }>;
  createOmpHostCallRouter(opts: {
    bindingId: string;
    sendInbound: (frame: Record<string, unknown>) => void;
    emitDraft?: HostCallRouterOptions['emitDraft'];
    bridge?: HostCallRouterOptions['bridge'];
    cwd?: string | undefined;
    worktreeRoot?: string | undefined;
    ctxOverrides?: Partial<NonNullable<HostCallRouterOptions['ctx']>> | undefined;
  }): HostCallRouter;
  applyPolicyHookToOmpOptions<T extends Parameters<typeof applyPolicyHookToDriverOptions>[0]>(driverOptions: T): ReturnType<typeof applyPolicyHookToDriverOptions>;
  getPolicyAudit(): PolicyHookAuditEntry[];
  listAttentionIntents(): ExternalNotifyIntent[];
  subscribeApprovalNotices(fn: (notice: ApprovalDeliveryNotice) => void): () => void;
  subscribeGateEvents(fn: (ev: GateUpdatedEvent) => void): () => void;
  startWebApproval(opts?: StartWebApprovalInput): Promise<ApprovalWebServerHandle>;
  close(): Promise<void>;
}

const POLICY_SHAPE_KEYS = new Set(Object.keys(PolicyRequestSchema.shape));

function sanitizePolicyRequest(raw: Record<string, unknown>, defaultAutonomy: 'A0' | 'A1' | 'A2' | 'A3' | 'A4' = 'A2'): PolicyRequest {
  const filtered: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(raw)) {
    if (POLICY_SHAPE_KEYS.has(k) && v !== undefined) filtered[k] = v;
  }
  if (filtered.autonomyProfile === undefined) filtered.autonomyProfile = defaultAutonomy;
  return PolicyRequestSchema.parse(filtered);
}

function isRecord(v: unknown): v is Record<string, unknown> {
  return !!v && typeof v === 'object' && !Array.isArray(v);
}

interface PermOpt {
  optionId: string;
  kind?: string;
  name?: string;
  title?: string;
  [key: string]: unknown;
}

function normalizeOptions(raw: unknown): PermOpt[] {
  if (!Array.isArray(raw)) return [];
  const out: PermOpt[] = [];
  for (const item of raw) {
    if (typeof item === 'string' && item) {
      out.push({ optionId: item, name: item });
      continue;
    }
    if (isRecord(item)) {
      const id = typeof item.optionId === 'string' && item.optionId ? item.optionId : typeof item.id === 'string' && item.id ? item.id : undefined;
      if (!id) continue;
      const opt: PermOpt = { optionId: id };
      if (typeof item.kind === 'string') opt.kind = item.kind;
      if (typeof item.name === 'string') opt.name = item.name;
      if (typeof item.label === 'string') opt.label = item.label;
      out.push(opt);
    }
  }
  return out;
}

function extractPermissionToolFields(rawReq: unknown): { toolKind: string; command?: string; cwd?: string; input?: Record<string, unknown> } {
  const rec = isRecord(rawReq) ? rawReq : {};
  const rawInner = isRecord(rec.raw) ? rec.raw : undefined;
  const toolCall = isRecord(rec.toolCall) ? rec.toolCall : undefined;
  const rawInput = toolCall && isRecord(toolCall.rawInput) ? toolCall.rawInput : undefined;
  const inputCandidate = rawInput ?? (rawInner && isRecord(rawInner.input) ? rawInner.input : undefined) ?? (isRecord(rec.input) ? rec.input : undefined);

  let toolKind =
    (typeof rawInner?.toolKind === 'string' && rawInner.toolKind) ||
    (typeof rawInner?.toolName === 'string' && rawInner.toolName) ||
    (typeof rec.toolKind === 'string' && rec.toolKind) ||
    (toolCall && typeof toolCall.kind === 'string' && toolCall.kind) ||
    '';

  const title = typeof rec.title === 'string' ? rec.title : '';
  const m = /^Allow tool:\s*([^\n]+)(?:\nCommand:\s*([\s\S]*))?$/m.exec(title);
  let commandFromTitle: string | undefined;
  if (m) {
    if (!toolKind) toolKind = m[1]!.trim();
    if (m[2] !== undefined) commandFromTitle = m[2].trim();
  }

  const command =
    (typeof rawInner?.command === 'string' && rawInner.command) ||
    (inputCandidate && typeof inputCandidate.command === 'string' && inputCandidate.command) ||
    commandFromTitle ||
    undefined;
  if (!toolKind) toolKind = command ? 'bash' : 'unknown';

  const cwd =
    (typeof rawInner?.cwd === 'string' && rawInner.cwd) ||
    (inputCandidate && typeof inputCandidate.cwd === 'string' && inputCandidate.cwd) ||
    undefined;

  const out: { toolKind: string; command?: string; cwd?: string; input?: Record<string, unknown> } = { toolKind };
  if (command) out.command = command;
  if (cwd) out.cwd = cwd;
  if (inputCandidate) out.input = inputCandidate;
  return out;
}

function resolveOptionForApprovalOutcome(outcome: ApprovalOutcome, options: PermOpt[], fallbackAllowId: string | null): string | null {
  if (outcome.outcome === 'allow_once' || outcome.outcome === 'selected') {
    const candidate = outcome.optionId ?? outcome.choice ?? '';
    if (candidate) {
      const byId = options.find((o) => o.optionId === candidate && o.kind !== 'allow_always');
      if (byId) return byId.optionId;
      const byName = options.find((o) => (o.name === candidate || o.label === candidate) && o.kind !== 'allow_always');
      if (byName) return byName.optionId;
    }
    if (outcome.outcome === 'allow_once' && fallbackAllowId) return fallbackAllowId;
    if (outcome.outcome === 'allow_once') {
      const onceKind = options.find((o) => o.kind === 'allow_once');
      if (onceKind) return onceKind.optionId;
    }
    return null;
  }
  if (outcome.outcome === 'reject') {
    return selectRejectOnceOptionId(options);
  }
  return null;
}

export async function createM2Services(options: M2ServicesOptions): Promise<M2Services> {
  const db = options.db;
  const cfg = options.config;
  const policyEngine = options.policyEngine; // single shared instance across every policy entry point

  const gatesService = new GatesService({ db, autoStartTimers: true });
  const attentionIntents: ExternalNotifyIntent[] = [];
  const attentionBridge = new AttentionBridge({
    systemNotifyEnabled: false,
    onExternalIntent: (intent) => {
      attentionIntents.push(intent);
      if (attentionIntents.length > 200) attentionIntents.shift();
    },
    onReport: () => {},
  });

  const noticeListeners = new Set<(notice: ApprovalDeliveryNotice) => void>();
  const gateListeners = new Set<(ev: GateUpdatedEvent) => void>();
  // Gate IDs managed via this M2 GatesService instance (broker/plugin/web opens). Kernel RunService
  // gates share the `gates` table but are never opened via this instance, so they stay on RunService.
  const m2OwnedGateIds = new Set<string>();

  const approvalBroker = new ApprovalBroker({
    db,
    gatesService,
    onDeliver: (notice) => {
      for (const fn of noticeListeners) {
        try { fn(notice); } catch {}
      }
    },
  });

  const unsubGatesForListeners = gatesService.subscribe((ev: GateUpdatedEvent) => {
    m2OwnedGateIds.add(ev.gateId);
    if (m2OwnedGateIds.size > 50_000) {
      const oldest = m2OwnedGateIds.values().next().value;
      if (oldest !== undefined) m2OwnedGateIds.delete(oldest);
    }
    for (const fn of gateListeners) {
      try { fn(ev); } catch {}
    }
  });

  const auditRing: PolicyHookAuditEntry[] = [];
  let policyHookServer: PolicyHookServer | null = null;
  let policyHookLaunch: PolicyHookLaunchConfig | null = null;
  let ownedShortHookDir: string | null = null;
  const origOmpExtraArgs = cfg.ompExtraArgs !== undefined ? [...cfg.ompExtraArgs] : undefined;
  const origOmpEnv = cfg.ompEnv !== undefined ? { ...cfg.ompEnv } : undefined;

  let prevOnDriverRequest:
    | ((info: { threadId: string; bindingId: string; driverKind: string }, req: DriverHostRequest) => Promise<PermissionOrUserResponse>)
    | undefined;
  let prevOnPolicyCheck: ((req: PolicyRequest) => PolicyDecision | Promise<PolicyDecision>) | undefined;
  let sessionOptsRef:
    | {
        onDriverRequest?: (info: { threadId: string; bindingId: string; driverKind: string }, req: DriverHostRequest) => Promise<PermissionOrUserResponse>;
        onPolicyCheck?: (req: PolicyRequest) => PolicyDecision | Promise<PolicyDecision>;
      }
    | undefined;

  const handleDriverRequest = async (
    info: { threadId: string; bindingId: string; driverKind: string },
    req: DriverHostRequest
  ): Promise<PermissionOrUserResponse> => {
    if (req.kind === 'policy_check') {
      const d = policyEngine.evaluate(req.request);
      if (d.decision === 'allow') return { outcome: 'selected', optionId: 'allow_once' };
      return { outcome: 'cancelled' };
    }

    if (req.kind === 'user_input') {
      if (prevOnDriverRequest) return prevOnDriverRequest(info, req);
      return { outcome: 'cancelled' };
    }

    const rawReq = req.request as unknown as Record<string, unknown>;
    const fields = extractPermissionToolFields(rawReq);
    const autonomyRaw = isRecord(rawReq.raw) && typeof rawReq.raw.autonomyProfile === 'string' ? rawReq.raw.autonomyProfile : undefined;
    const policyInput: Record<string, unknown> = {
      toolKind: fields.toolKind,
      toolName: fields.toolKind,
      ...(fields.command !== undefined ? { command: fields.command } : {}),
      ...(fields.cwd !== undefined ? { cwd: fields.cwd } : {}),
      ...(fields.input !== undefined ? { input: fields.input } : {}),
      autonomyProfile: autonomyRaw ?? 'A2',
      bindingId: info.bindingId,
      metadata: { threadId: info.threadId, driverKind: info.driverKind },
    };
    const policyReq = sanitizePolicyRequest(policyInput);
    const decision = policyEngine.evaluate(policyReq);
    const options = normalizeOptions(req.request.options);
    const allowOnceId = selectAllowOnceOptionId(options);

    if (decision.decision === 'allow' && allowOnceId !== null) {
      return { outcome: 'selected', optionId: allowOnceId };
    }
    if (decision.decision === 'deny') {
      const rejectOnceId = selectRejectOnceOptionId(options);
      return rejectOnceId !== null ? { outcome: 'selected', optionId: rejectOnceId } : { outcome: 'cancelled' };
    }

    // ask_user (or allow without a safe allow_once option): never auto-select allow_always.
    if (optionsFlagEnabled('autoApprovePermissions')) {
      if (prevOnDriverRequest) return prevOnDriverRequest(info, req);
      if (allowOnceId !== null) return { outcome: 'selected', optionId: allowOnceId };
    }

    const summaryText = typeof rawReq.summary === 'string' ? rawReq.summary : undefined;
    const title = (typeof req.request.title === 'string' && req.request.title) || summaryText || `Permission: ${fields.toolKind}`;
    const choices = options.map((o) => {
      const ch: { id: string; label: string; kind?: string } = {
      id: o.optionId,
      label: o.name ?? (typeof o.label === 'string' ? o.label : o.optionId),
    };
      if (o.kind !== undefined) ch.kind = o.kind;
      return ch;
    });
    const risk = req.request.riskClass ?? 'medium';
    const spec: OpenGateSpec & { requestId?: string; threadId?: string; bindingId?: string; meta?: Record<string, unknown> } = {
      kind: 'permission',
      title: title.slice(0, 500),
      workUnitKey: `thread:${info.threadId}`,
      gateKey: `perm:${req.request.requestId || crypto.randomUUID()}`,
      requestId: req.request.requestId,
      threadId: info.threadId,
      bindingId: info.bindingId,
      riskClass: risk,
      choices: choices.length > 0 ? choices : ['allow_once', 'reject_once'],
      ...(allowOnceId !== null ? { recommended: allowOnceId } : {}),
      meta: {
        toolKind: fields.toolKind,
        ...(fields.command !== undefined ? { command: fields.command } : {}),
        ...(summaryText !== undefined ? { summary: summaryText } : {}),
        policyReasonCode: decision.reasonCode,
      },
    };
    const handle = await approvalBroker.openApproval(spec);
    const outcome = await handle.outcome;
    const picked = resolveOptionForApprovalOutcome(outcome, options, allowOnceId);
    if (picked) return { outcome: 'selected', optionId: picked };
    if (outcome.outcome === 'allow_once') {
      const anyAllow = options.find((o) => o.kind !== 'allow_always' && o.kind !== 'reject_always' && !/always/i.test(o.optionId));
      if (anyAllow) return { outcome: 'selected', optionId: anyAllow.optionId };
    }
    return { outcome: 'cancelled' };
  };

  function optionsFlagEnabled(_name: string): boolean {
    return options.autoApprovePermissions === true;
  }

  if (options.sessionService) {
    sessionOptsRef = (options.sessionService as unknown as { opts: NonNullable<typeof sessionOptsRef> }).opts;
    prevOnDriverRequest = sessionOptsRef.onDriverRequest;
    prevOnPolicyCheck = sessionOptsRef.onPolicyCheck;
    sessionOptsRef.onDriverRequest = handleDriverRequest;
    sessionOptsRef.onPolicyCheck = (req: PolicyRequest) => policyEngine.evaluate(req);
  }

  // ACP PermissionRouter shares the exact same policyEngine instance and ApprovalBroker.
  const permissionRouter = new FacadePermissionRouter({
    policyEngine: {
      evaluate: (input: PolicyEvaluatorInput) => {
        const policyReq = sanitizePolicyRequest(input as unknown as Record<string, unknown>, input.autonomyProfile ?? 'A2');
        return policyEngine.evaluate(policyReq);
      },
    },
    approvalBroker: {
      openApproval: async (spec) => {
        const openSpec: OpenGateSpec & { requestId?: string; threadId?: string; bindingId?: string } = {
          title: String(spec.title ?? 'Permission'),
          kind: typeof spec.kind === 'string' ? spec.kind : 'permission',
        };
        const openRec = openSpec as unknown as Record<string, unknown>;
        for (const k of ['summary', 'gateKey', 'workUnitKey', 'requestId', 'threadId', 'bindingId', 'recommended'] as const) {
          if (typeof spec[k] === 'string') openRec[k] = spec[k];
        }
        if (Array.isArray(spec.choices)) openSpec.choices = spec.choices as OpenGateSpec['choices'];
        if (spec.riskClass === 'low' || spec.riskClass === 'medium' || spec.riskClass === 'high') openSpec.riskClass = spec.riskClass;
        if (isRecord(spec.meta)) openSpec.meta = spec.meta;
        const h = await approvalBroker.openApproval(openSpec);
        return {
          gateId: h.gateId,
          requestId: h.requestId,
          outcome: h.outcome,
          isSettled: () => h.isSettled(),
          cancel: (reason?: string) => h.cancel(reason),
        };
      },
      cancelPendingForThread: (threadId, reason) => approvalBroker.cancelPendingForThread(threadId, reason),
      cancelApproval: (gateId, reason) => approvalBroker.cancelApproval(gateId, reason),
      completeApproval: (input) =>
        approvalBroker.completeApproval({
          gateId: input.gateId,
          choice: input.choice,
          ...(input.actorPrincipalId !== undefined ? { actorPrincipalId: input.actorPrincipalId } : {}),
          ...(input.note !== undefined ? { note: input.note } : {}),
          ...(input.sourceEndpoint !== undefined ? { sourceEndpoint: input.sourceEndpoint } : {}),
        }),
    },
  });

  if (!options.disablePolicyHook) {
    let hookSockPath = options.policyHookSocketPath;
    if (!hookSockPath) {
      const defaultDir = path.dirname(cfg.socketPath);
      const candidate = path.join(defaultDir, 'wb-pol.sock');
      if (Buffer.byteLength(candidate, 'utf8') < 100) hookSockPath = candidate;
    }
    if (!hookSockPath) {
      const shortDir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'wb-m2-hook-')));
      ownedShortHookDir = shortDir;
      hookSockPath = path.join(shortDir, 'pol.sock');
    }
    if (Buffer.byteLength(hookSockPath, 'utf8') >= 100) {
      throw new Error(`Policy hook socket path exceeds Unix socket sun_path budget: ${hookSockPath}`);
    }
    policyHookServer = new PolicyHookServer({
      socketPath: hookSockPath,
      policyEngine,
      context: { autonomyProfile: 'A2' },
      onAskUser: 'block',
      onAudit: (entry) => {
        auditRing.push(entry);
        if (auditRing.length > 500) auditRing.shift();
      },
    });
    await policyHookServer.start();
    policyHookLaunch = buildPolicyHookLaunchConfig({
      socketPath: policyHookServer.socketPath,
      nonce: policyHookServer.nonce,
      existingExtraArgs: cfg.ompExtraArgs ?? [],
      existingEnv: cfg.ompEnv ?? {},
    });
    cfg.ompExtraArgs = [...policyHookLaunch.extraArgs];
    cfg.ompEnv = { ...policyHookLaunch.env };
  }

  const bridgeCore = createBridgeCoreService({
    db,
    gatesService,
    sessionService: options.sessionService,
    permissionRouter,
    approvalBroker,
  });

  const webTokenStore = new TokenExchangeStore();
  let webApproval: ApprovalWebServerHandle | null = null;
  let webApprovalPromise: Promise<ApprovalWebServerHandle> | null = null;
  let closePromise: Promise<void> | null = null;

  const services: M2Services = {
    policyEngine,
    gatesService,
    approvalBroker,
    permissionRouter,
    attentionBridge,
    policyHookServer,
    policyHookSocketPath: policyHookServer?.socketPath ?? null,
    policyHookNonce: policyHookServer?.nonce ?? null,
    policyHookLaunch,
    bridgeCore,
    m2OwnedGateIds,
    isM2ManagedGate: (gateId) => m2OwnedGateIds.has(gateId),
    webTokenStore,
    get webApproval() {
      return webApproval;
    },
    evaluatePolicy: (req) => policyEngine.evaluate(req),
    handleDriverRequest,
    handleFacadePermission: (input) => permissionRouter.handlePermissionRequest(input),
    createOmpHostCallRouter(opts) {
      const defaultBridge: HostCallRouterOptions['bridge'] = {
        call: async () => ({ content: [{ type: 'text', text: 'bridge tool call unavailable in pure policy router' }], isError: true }),
      } as unknown as HostCallRouterOptions['bridge'];

      const ctx: NonNullable<HostCallRouterOptions['ctx']> = {
        principalId: 'local-omp-driver',
        onPolicyCheck: (req) => policyEngine.evaluate(req),
        onRequest: (dreq) =>
          handleDriverRequest({ threadId: opts.bindingId, bindingId: opts.bindingId, driverKind: 'omp-rpc' }, dreq),
      };
      if (opts.ctxOverrides) Object.assign(ctx, opts.ctxOverrides);

      const routerOpts: HostCallRouterOptions = {
        bindingId: opts.bindingId,
        bridge: opts.bridge ?? defaultBridge,
        sendInbound: opts.sendInbound,
        emitDraft: opts.emitDraft ?? (() => {}),
        policyEngine,
        ctx,
      };
      if (opts.cwd !== undefined) routerOpts.cwd = opts.cwd;
      if (opts.worktreeRoot !== undefined) routerOpts.worktreeRoot = opts.worktreeRoot;
      return new HostCallRouter(routerOpts);
    },
    applyPolicyHookToOmpOptions(driverOptions) {
      if (!policyHookServer) throw new Error('PolicyHookServer disabled on this daemon');
      return applyPolicyHookToDriverOptions(driverOptions, {
        socketPath: policyHookServer.socketPath,
        nonce: policyHookServer.nonce,
      });
    },
    getPolicyAudit: () => [...auditRing],
    listAttentionIntents: () => [...attentionIntents],
    subscribeApprovalNotices(fn) {
      noticeListeners.add(fn);
      return () => noticeListeners.delete(fn);
    },
    subscribeGateEvents(fn) {
      gateListeners.add(fn);
      return () => gateListeners.delete(fn);
    },
    startWebApproval(opts = {}) {
      if (webApproval) return Promise.resolve(webApproval);
      if (webApprovalPromise) return webApprovalPromise;
      webApprovalPromise = startApprovalWebServer({
        bind: opts.bind ?? '127.0.0.1',
        port: opts.port ?? 0,
        gateService: {
          listGates: (q) => gatesService.listGates(q),
          resolveGate: (input) => {
            const resolveInput: ResolveGateInput = {
              gateId: String(input.gateId),
              choice: String(input.choice),
            };
            if (typeof input.note === 'string' && input.note.length > 0) resolveInput.note = input.note;
            if (typeof input.expectedRevision === 'number') resolveInput.expectedRevision = input.expectedRevision;
            if (typeof input.idempotencyKey === 'string') resolveInput.idempotencyKey = input.idempotencyKey;
            if (typeof input.actorPrincipalId === 'string') resolveInput.actorPrincipalId = input.actorPrincipalId;
            return gatesService.resolveGate(resolveInput);
          },
        },
        tokenStore: webTokenStore,
        ...(opts.publicOrigin !== undefined ? { publicOrigin: opts.publicOrigin } : {}),
        ...(opts.staticDir !== undefined ? { staticDir: opts.staticDir } : {}),
      }).then((h) => {
        webApproval = h;
        return h;
      }).finally(() => {
        webApprovalPromise = null;
      });
      return webApprovalPromise;
    },
    close() {
      if (closePromise) return closePromise;
      closePromise = (async () => {
        if (sessionOptsRef) {
          if (prevOnDriverRequest) sessionOptsRef.onDriverRequest = prevOnDriverRequest;
          else delete sessionOptsRef.onDriverRequest;
          if (prevOnPolicyCheck) sessionOptsRef.onPolicyCheck = prevOnPolicyCheck;
          else delete sessionOptsRef.onPolicyCheck;
        }
        try {
          approvalBroker.dispose();
        } catch {}
        try { unsubGatesForListeners(); } catch {}
        try { attentionBridge.close(); } catch {}
        try { gatesService.close(); } catch {}
        try { await policyHookServer?.close(); } catch {}
        if (webApproval) {
          try { await webApproval.close(); } catch {}
          webApproval = null;
        }

        if (origOmpExtraArgs !== undefined) cfg.ompExtraArgs = origOmpExtraArgs;
        else delete cfg.ompExtraArgs;
        if (origOmpEnv !== undefined) cfg.ompEnv = origOmpEnv;
        else delete cfg.ompEnv;

        if (ownedShortHookDir) {
          const base = fs.realpathSync(os.tmpdir());
          if (ownedShortHookDir.startsWith(base + path.sep) && path.basename(ownedShortHookDir).startsWith('wb-m2-hook-')) {
            try { fs.rmSync(ownedShortHookDir, { recursive: true, force: true }); } catch {}
          }
          ownedShortHookDir = null;
        }
      })();
      return closePromise;
    },
  };

  return services;
}
