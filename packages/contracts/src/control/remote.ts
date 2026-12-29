import { z } from 'zod';
import { WEB_API_ROUTES } from './core.js';
import type { ControlMethodSpec } from './core.js';
import { DomainEventSchema } from '../events.js';

export const REMOTE_SCOPES = [
  'gate:read',
  'gate:resolve',
  'task:read',
  'task:submit',
  'task:control',
  'runner:enroll',
  'runner:dispatch',
  'admin:pair',
  'admin:runner',
  'evidence:read',
  'gate:resolve:high',
  'task:steer',
  'task:interrupt',
  'runner:read',
] as const;

export type RemoteScopeName = (typeof REMOTE_SCOPES)[number];

export const SemanticScopeSchema = z.enum(REMOTE_SCOPES);
export type SemanticScope = z.infer<typeof SemanticScopeSchema>;

export const DEFAULT_REMOTE_SCOPES = ['gate:read', 'task:read', 'evidence:read'] as const;

export const STEP_UP_WINDOW_MS = 5 * 60_000;
export const MAX_STEP_UP_SKEW_MS = 30_000;

export function expandSemanticScopes(scopes: readonly string[]): string[] {
  const out: string[] = [];
  const push = (s: string) => {
    if (!out.includes(s)) out.push(s);
  };
  for (const s of scopes) {
    push(s);
    if (s === 'task:control') {
      push('task:steer');
      push('task:interrupt');
    }
  }
  return out;
}

export function hasRemoteScope(grantedScopes: readonly string[], requiredScope: string): boolean {
  return expandSemanticScopes(grantedScopes).includes(requiredScope);
}

export class RemoteSecurityError extends Error {
  readonly code: string;
  readonly domainCode: string;
  readonly reasonCode: string;
  readonly details?: Record<string, unknown>;

  constructor(code: string, reasonCode: string, message: string, details?: Record<string, unknown>) {
    super(message);
    this.name = 'RemoteSecurityError';
    this.code = code;
    this.domainCode = code;
    this.reasonCode = reasonCode;
    if (details !== undefined) this.details = details;
  }
}

export function assertScopeSubset(requested: readonly string[], allowedByCaller: readonly string[]): void {
  const allowed = new Set(allowedByCaller);
  for (const s of requested) {
    if (!allowed.has(s)) {
      throw new RemoteSecurityError(
        'POLICY_DENIED',
        'FORBIDDEN_SCOPE_ESCALATION',
        `Requested scope '${s}' is not within caller's scopes`
      );
    }
  }
}

export interface StepUpSessionLike {
  last_step_up_at?: number | null;
  lastStepUpAt?: number | null;
}

export function isRecentStepUp(session: StepUpSessionLike | null | undefined, maxAgeMs = STEP_UP_WINDOW_MS, now = Date.now()): boolean {
  if (!session) return false;
  const at = session.last_step_up_at !== undefined ? session.last_step_up_at : session.lastStepUpAt;
  if (at === null || at === undefined || typeof at !== 'number' || !Number.isFinite(at)) return false;
  const effectiveMax = Math.min(maxAgeMs, STEP_UP_WINDOW_MS);
  const delta = now - at;
  return delta >= -MAX_STEP_UP_SKEW_MS && delta <= effectiveMax;
}

export function assertRecentStepUp(session: StepUpSessionLike | null | undefined, maxAgeMs = STEP_UP_WINDOW_MS, now = Date.now()): void {
  if (!isRecentStepUp(session, maxAgeMs, now)) {
    throw new RemoteSecurityError('POLICY_DENIED', 'STEP_UP_REQUIRED', 'Recent Passkey UV step-up is required');
  }
}

export const REMOTE_WEB_ROUTES = WEB_API_ROUTES;

export const REMOTE_SECURITY_ROUTES = {
  wsTicket: 'POST /api/v1/security/ws-ticket',
  stepUpChallenge: 'POST /api/v1/security/step-up/challenge',
  stepUpVerify: 'POST /api/v1/security/step-up/verify',
  webauthnRegisterOptions: 'POST /api/v1/security/webauthn/register/options',
  webauthnRegisterVerify: 'POST /api/v1/security/webauthn/register/verify',
  sessions: 'GET /api/v1/security/sessions',
  sessionRevoke: 'DELETE /api/v1/security/sessions/:id',
} as const;

export type RemoteWebRouteKey = keyof typeof REMOTE_WEB_ROUTES;
export type RemoteSecurityRouteKey = keyof typeof REMOTE_SECURITY_ROUTES;

function renderRoutePath(entry: string, params?: Record<string, string | number>): string {
  const pathPart = entry.slice(entry.indexOf(' ') + 1);
  return pathPart.replace(/:([A-Za-z0-9_]+)/g, (_match, key: string) => {
    const v = params?.[key];
    if (v === undefined) throw new Error(`Missing route parameter '${key}' for '${entry}'`);
    return encodeURIComponent(String(v));
  });
}

export function remoteApiPath(kind: RemoteWebRouteKey, params?: Record<string, string | number>): string {
  return renderRoutePath(REMOTE_WEB_ROUTES[kind], params);
}

export function remoteSecurityApiPath(kind: RemoteSecurityRouteKey, params?: Record<string, string | number>): string {
  return renderRoutePath(REMOTE_SECURITY_ROUTES[kind], params);
}

export const WEB_SECURITY_PATHS = Object.freeze(
  Object.fromEntries(
    Object.entries(REMOTE_SECURITY_ROUTES).map(([k, v]) => [k, v.slice(v.indexOf(' ') + 1)])
  ) as Record<RemoteSecurityRouteKey, string>
);

export const REMOTE_ALLOWED_METHODS = [
  'remote.invite.create',
  'remote.invite.revoke',
  'remote.device.list',
  'remote.device.revoke',
  'remote.principal.grantScopes',
  'remote.runner.list',
  'remote.runner.quarantine',
  'remote.runner.resume',
  'remote.sync.subscribe',
] as const;

export type RemoteAllowedMethod = (typeof REMOTE_ALLOWED_METHODS)[number];

export const REMOTE_FORBIDDEN_METHOD_PATTERNS: readonly RegExp[] = Object.freeze([
  /^terminal\./i,
  /^shell\./i,
  /exec/i,
  /spawn/i,
  /^fs\.(write|delete|rm|unlink)/i,
  /^fs\.(put|create|truncate|chmod|chown|mkdir)/i,
  /^config\.(apply|set|patch|write)/i,
  /cliPath/i,
  /binaryPath/i,
  /(^|\.)(bind|funnel|serve)(\.|$)/i,
  /auth\.mode/i,
  /stdio/i,
  /auto.?merge/i,
  /force.?push/i,
  /(^|\.)merge(\.|$)/i,
  /^pool\.(import|admit)(\.|$)/,
  /^data\.(purge|backup|sweep|archive|verifyRestore)(\.|$)/,
  /register.*stdio/i,
  /update.*config/i,
]);

const REMOTE_ALLOWED_SET: ReadonlySet<string> = new Set(REMOTE_ALLOWED_METHODS);

export function isRemoteMethodAllowed(method: string): boolean {
  if (typeof method !== 'string' || !REMOTE_ALLOWED_SET.has(method)) return false;
  return !REMOTE_FORBIDDEN_METHOD_PATTERNS.some((re) => re.test(method));
}

export function assertRemoteMethodAllowed(method: string): void {
  if (!isRemoteMethodAllowed(method)) {
    throw new RemoteSecurityError(
      'POLICY_DENIED',
      'METHOD_NOT_ALLOWED_FOR_REMOTE',
      `METHOD_NOT_ALLOWED_FOR_REMOTE: method '${method}' is not in the remote allowlist or matches a forbidden pattern`,
      { method }
    );
  }
}

export const RemoteResourceKindSchema = z.enum(['task', 'gate', 'evidence', 'thread', 'session_binding']);
export type RemoteResourceKind = z.infer<typeof RemoteResourceKindSchema>;

export interface RemoteResourceAclInput {
  ownerAccountId: string | null | undefined;
  grants?: ReadonlyArray<{ granteeAccountId: string; scopes: readonly string[]; expiresAt?: number | null }>;
}

export function canAccessRemoteResource(
  caller: { accountId: string; channelKind?: string; scopes?: readonly string[] },
  resource: RemoteResourceAclInput | undefined,
  opts?: { now?: number; requiredScope?: string }
): { allowed: boolean; canClaim: boolean } {
  if (!resource || resource.ownerAccountId === null || resource.ownerAccountId === undefined) {
    const canClaim = caller.channelKind === 'uds-owner';
    return { allowed: canClaim, canClaim };
  }
  if (resource.ownerAccountId === caller.accountId) return { allowed: true, canClaim: false };
  const now = opts?.now ?? Date.now();
  const required = opts?.requiredScope;
  for (const g of resource.grants ?? []) {
    if (g.granteeAccountId !== caller.accountId) continue;
    if (g.expiresAt !== null && g.expiresAt !== undefined && g.expiresAt <= now) continue;
    if (required === undefined || hasRemoteScope(g.scopes, required)) return { allowed: true, canClaim: false };
  }
  return { allowed: false, canClaim: false };
}

const SemanticScopeList = z.array(SemanticScopeSchema);

export const InviteCreateRequestSchema = z
  .object({
    scopes: SemanticScopeList.optional(),
    ttlMs: z.number().int().positive().max(600_000).optional(),
    ttlSeconds: z.number().int().positive().max(600).optional(),
    kindFor: z.enum(['device', 'human']).optional(),
    label: z.string().max(200).optional(),
  })
  .strict();

export const InviteCreateResponseSchema = z
  .object({
    token: z.string().min(1),
    tokenHash: z.string().min(1).optional(),
    inviteUrl: z.string().min(1).optional(),
    scopes: z.array(z.string()),
    defaultScopes: z.array(z.string()).optional(),
    expiresAt: z.number().int().nonnegative(),
  })
  .strict();

export const InviteRevokeRequestSchema = z
  .object({
    tokenHash: z.string().min(1).optional(),
    token: z.string().min(1).optional(),
  })
  .strict()
  .superRefine((v, ctx) => {
    if (!v.tokenHash && !v.token) ctx.addIssue({ code: 'custom', message: 'tokenHash or token required', path: ['tokenHash'] });
  });

export const PrincipalDtoSchema = z
  .object({
    id: z.string().min(1),
    accountId: z.string().min(1),
    kind: z.enum(['device', 'runner', 'service', 'human']),
    displayName: z.string(),
    scopes: z.array(z.string()),
    authzVersion: z.number().int().min(1),
    publicKeyFingerprint: z.string().nullable().optional(),
    createdAt: z.number().int().nonnegative(),
    lastAuthenticatedAt: z.number().int().nonnegative().nullable().optional(),
    revokedAt: z.number().int().nonnegative().nullable().optional(),
  })
  .strict();

export const DeviceListRequestSchema = z
  .object({
    includeRevoked: z.boolean().optional(),
  })
  .strict();

export const DeviceListResponseSchema = z
  .object({
    devices: z.array(PrincipalDtoSchema),
  })
  .strict();

export const DeviceRevokeRequestSchema = z
  .object({
    principalId: z.string().min(1),
    reason: z.string().max(512).optional(),
  })
  .strict();

export const DeviceRevokeResponseSchema = z
  .object({
    principalId: z.string().min(1),
    revoked: z.boolean(),
    revokedAt: z.number().int().nonnegative(),
  })
  .strict();

export const GrantScopesRequestSchema = z
  .object({
    targetPrincipalId: z.string().min(1),
    scopes: SemanticScopeList.min(1),
    mode: z.enum(['replace', 'add']).optional(),
  })
  .strict();

export const GrantScopesResponseSchema = z
  .object({
    principalId: z.string().min(1),
    scopes: z.array(z.string()),
    authzVersion: z.number().int().min(1),
  })
  .strict();

export const RunnerStatusSchema = z.enum(['online', 'draining', 'quarantined', 'offline', 'reconciling']);

export const RunnerDtoSchema = z
  .object({
    principalId: z.string().min(1),
    accountId: z.string().optional(),
    status: RunnerStatusSchema,
    labels: z.record(z.string(), z.string()).optional(),
    capabilities: z.record(z.string(), z.unknown()).optional(),
    allowedProjects: z.array(z.string()).optional(),
    runnerGeneration: z.number().int().nonnegative().optional(),
    lastHeartbeatAt: z.number().int().nonnegative().nullable().optional(),
    updatedAt: z.number().int().nonnegative().optional(),
  })
  .strict();

export const RunnerListRequestSchema = z
  .object({
    status: RunnerStatusSchema.optional(),
  })
  .strict();

export const RunnerListResponseSchema = z
  .object({
    runners: z.array(RunnerDtoSchema),
  })
  .strict();

export const RunnerQuarantineRequestSchema = z
  .object({
    principalId: z.string().min(1).optional(),
    runnerId: z.string().min(1).optional(),
    reason: z.string().min(1).max(1024).optional(),
  })
  .strict()
  .superRefine((v, ctx) => {
    if (!v.principalId && !v.runnerId) ctx.addIssue({ code: 'custom', message: 'principalId or runnerId required', path: ['principalId'] });
  });

export const RunnerQuarantineResponseSchema = z
  .object({
    runnerId: z.string().min(1),
    status: RunnerStatusSchema,
    quarantined: z.boolean(),
  })
  .strict();

export const RunnerResumeRequestSchema = z
  .object({
    principalId: z.string().min(1).optional(),
    runnerId: z.string().min(1).optional(),
  })
  .strict()
  .superRefine((v, ctx) => {
    if (!v.principalId && !v.runnerId) ctx.addIssue({ code: 'custom', message: 'principalId or runnerId required', path: ['principalId'] });
  });

export const RunnerResumeResponseSchema = z
  .object({
    runnerId: z.string().min(1),
    status: RunnerStatusSchema,
    resumed: z.boolean(),
  })
  .strict();

export const SyncSubscribeRequestSchema = z
  .object({
    afterSeq: z.number().int().nonnegative().optional(),
    taskId: z.string().min(1).optional(),
  })
  .strict();

const remoteSpecsList: ControlMethodSpec[] = [
  {
    name: 'remote.invite.create',
    request: InviteCreateRequestSchema,
    response: InviteCreateResponseSchema,
    requiredScope: 'admin:pair',
    kind: 'command',
  },
  {
    name: 'remote.invite.revoke',
    request: InviteRevokeRequestSchema,
    response: z.object({ revoked: z.boolean(), tokenHash: z.string().optional() }).strict(),
    requiredScope: 'admin:pair',
    kind: 'command',
  },
  {
    name: 'remote.device.list',
    request: DeviceListRequestSchema,
    response: DeviceListResponseSchema,
    requiredScope: 'admin:pair',
    kind: 'query',
  },
  {
    name: 'remote.device.revoke',
    request: DeviceRevokeRequestSchema,
    response: DeviceRevokeResponseSchema,
    requiredScope: 'admin:pair',
    kind: 'command',
  },
  {
    name: 'remote.principal.grantScopes',
    request: GrantScopesRequestSchema,
    response: GrantScopesResponseSchema,
    requiredScope: 'admin:pair',
    kind: 'command',
  },
  {
    name: 'remote.runner.list',
    request: RunnerListRequestSchema,
    response: RunnerListResponseSchema,
    requiredScope: 'runner:read',
    kind: 'query',
  },
  {
    name: 'remote.runner.quarantine',
    request: RunnerQuarantineRequestSchema,
    response: RunnerQuarantineResponseSchema,
    requiredScope: 'admin:runner',
    kind: 'command',
  },
  {
    name: 'remote.runner.resume',
    request: RunnerResumeRequestSchema,
    response: RunnerResumeResponseSchema,
    requiredScope: 'admin:runner',
    kind: 'command',
  },
  {
    name: 'remote.sync.subscribe',
    request: SyncSubscribeRequestSchema,
    response: DomainEventSchema,
    requiredScope: 'task:read',
    kind: 'subscription',
  },
];

export const remoteControlSpecs: Record<string, ControlMethodSpec> = Object.freeze(
  Object.fromEntries(remoteSpecsList.map((s) => [s.name, s]))
);

export const remote = remoteControlSpecs;
export const remoteControlGroup = Object.freeze({ remote: remoteControlSpecs });
