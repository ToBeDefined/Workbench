import fs from 'node:fs';
import path from 'node:path';
import { RequestError, type RequestPermissionRequest } from '@agentclientprotocol/sdk';
import type { CallerScope, PolicyDecision, PolicyRequest } from '@wb/contracts/policy';
import {
  registerAcpHostRequestBridge,
  registerAcpSessionExtension,
  type AcpHostRequestBridge,
} from './session.js';
import {
  PermissionRouter,
  autoSelectAllowOnceChoice,
  normalizeAcpPermissionRequest,
  type NormalizedPermissionRequest,
  type PermissionHandler,
  type PermissionResponseChoice,
} from './permission-router.js';

export { PermissionRouter } from './permission-router.js';
export type {
  PermissionHandler,
  NormalizedPermissionRequest,
  PermissionResponseChoice,
} from './permission-router.js';

export type HostFsMethod = 'fs/read_text_file' | 'fs/write_text_file';

export interface HostRpcReplyLike {
  result?: unknown;
  error?: { code: number; message: string; data?: Record<string, unknown> };
}

/**
 * Structural ports compatible with @wb/host-tools handleFsRequest and TerminalHost.handle,
 * injected by composition root (runtime-acp layers do not import host-tools directly).
 */
export type HostFsHandlerPort = (method: HostFsMethod, params: unknown, ctx: any) => Promise<HostRpcReplyLike>;
export type HostTerminalHandlerPort = (method: string, params: unknown, ctx: any) => Promise<HostRpcReplyLike>;

export interface RootSetLike {
  roots?: readonly string[];
  read?: readonly string[];
  write?: readonly string[];
  cwd?: string;
}

export interface HostBridgeOptions {
  fsHandler?: HostFsHandlerPort;
  terminalHandler?: HostTerminalHandlerPort;
  permissionHandler?: PermissionHandler;
  permissionRouter?: PermissionRouter;
  rootSet?: RootSetLike | readonly string[];
  getRootSet?: (reqSessionId: string, info: { nativeSessionId: string; bindingId: string }) => RootSetLike | readonly string[];
  policy?: { evaluate(req: PolicyRequest): PolicyDecision };
  getPolicy?: (reqSessionId: string, info: { nativeSessionId: string; bindingId: string }) => { evaluate(req: PolicyRequest): PolicyDecision } | undefined;
  callerScope?: CallerScope;
  getChildCwd?: (childSessionId: string, parentNativeSessionId: string) => string | undefined;
  autoAllowOnceByDefault?: boolean;
  permissionTimeoutMs?: number;
  /** Optional roots-only override per child session id (computed externally from subagent_update.cwd). */
  getChildRoots?: (childSessionId: string) => RootSetLike | undefined;
}

export function isHostToolsEnabledOnSpec(spec: { metadata?: Record<string, unknown> }): boolean {
  return spec.metadata?.hostTools === true;
}

export function withHostToolsSwitch<T extends { metadata?: Record<string, unknown> }>(spec: T, enabled: boolean): T {
  return { ...spec, metadata: { ...spec.metadata, hostTools: enabled } };
}

/** Normalize rootSet (array or structured) to a copy without mutating caller object. */
export function normalizeHostRootSet(rootSet: RootSetLike | readonly string[], defaultCwd?: string): RootSetLike & { roots: string[] } {
  if (Array.isArray(rootSet)) {
    const arr = [...rootSet];
    return { roots: arr, read: [...arr], write: [...arr], ...(defaultCwd !== undefined ? { cwd: defaultCwd } : {}) };
  }
  const obj = rootSet as RootSetLike;
  const base = [...(obj.roots ?? obj.write ?? obj.read ?? [])];
  const cwdVal = obj.cwd ?? defaultCwd;
  return {
    roots: [...base],
    read: [...(obj.read ?? base)],
    write: [...(obj.write ?? base)],
    ...(cwdVal !== undefined ? { cwd: cwdVal } : {}),
  };
}

function rootsContain(root: string, target: string): boolean {
  const rel = path.relative(path.resolve(root), path.resolve(target));
  return rel === '' || (rel !== '..' && !rel.startsWith(`..${path.sep}`) && !path.isAbsolute(rel));
}

/**
 * Derives child effective root set from subagent_update.cwd while guaranteeing child roots NEVER
 * expand beyond parent's allowed root boundaries. If child cwd escapes parent roots, returns ok:false.
 */
export function deriveChildEffectiveRootSet(
  parentRootSet: RootSetLike | readonly string[],
  childCwd: string | undefined,
  parentCwd?: string,
): { ok: true; rootSet: RootSetLike & { roots: string[] }; effectiveCwd: string } | { ok: false; reasonCode: string; message: string } {
  const p = normalizeHostRootSet(parentRootSet, parentCwd);
  const allParentRoots = new Set<string>([...(p.read ?? []), ...(p.write ?? []), ...p.roots]);
  if (allParentRoots.size === 0) return { ok: false, reasonCode: 'empty_parent_roots', message: 'parent root set is empty' };

  const rawChildCwd = childCwd && childCwd.length > 0 ? childCwd : (parentCwd ?? p.cwd ?? [...allParentRoots][0]!);
  let resolvedChildCwd = path.resolve(rawChildCwd);
  try {
    if (fs.existsSync(resolvedChildCwd)) resolvedChildCwd = fs.realpathSync.native(resolvedChildCwd);
  } catch {
    // keep path.resolve fallback
  }

  const parentRealRoots: string[] = [];
  for (const r of allParentRoots) {
    try { parentRealRoots.push(fs.existsSync(r) ? fs.realpathSync.native(r) : path.resolve(r)); } catch { parentRealRoots.push(path.resolve(r)); }
  }

  if (!parentRealRoots.some((r) => rootsContain(r, resolvedChildCwd))) {
    return {
      ok: false,
      reasonCode: 'child_cwd_outside_parent_roots',
      message: `child cwd '${resolvedChildCwd}' is outside parent allowed roots — child cannot bypass parent root set`,
    };
  }

  // Child root set uses parent's bounded read/write roots + child effective cwd, never wider than parent.
  return {
    ok: true,
    rootSet: {
      roots: [...(p.roots.length > 0 ? p.roots : (p.write ?? []))],
      read: [...(p.read ?? p.roots)],
      write: [...(p.write ?? p.roots)],
      cwd: resolvedChildCwd,
    },
    effectiveCwd: resolvedChildCwd,
  };
}

// Registry tracking child cwd announced in subagent_update.cwd per parent native session id
const childCwdRegistry = new Map<string, Map<string, string>>();

export function getChildCwdFromSubagentUpdates(parentNativeSessionId: string, childSessionId: string): string | undefined {
  return childCwdRegistry.get(parentNativeSessionId)?.get(childSessionId);
}

export function recordChildCwdFromUpdate(parentNativeSessionId: string, childSessionId: string, cwd: string | null | undefined): void {
  if (!cwd || typeof cwd !== 'string') return;
  let inner = childCwdRegistry.get(parentNativeSessionId);
  if (!inner) {
    inner = new Map();
    childCwdRegistry.set(parentNativeSessionId, inner);
  }
  inner.set(childSessionId, cwd);
}

export function clearChildCwdRegistry(): void {
  childCwdRegistry.clear();
}

export function installChildCwdTrackerExtension(): void {
  registerAcpSessionExtension('host-bridge-child-cwd', {
    onSessionUpdate(update, sctx) {
      const u = update as unknown as Record<string, unknown>;
      if (u.sessionUpdate === 'subagent_update' && typeof u.sessionId === 'string' && typeof u.cwd === 'string') {
        recordChildCwdFromUpdate(sctx.nativeSessionId, u.sessionId, u.cwd);
      }
      return null;
    },
  });
}

installChildCwdTrackerExtension();

function toWireFsError(err: { code: number; message: string; data?: Record<string, unknown> }): RequestError {
  return new RequestError(err.code, err.message, err.data);
}

export function buildPermissionHandlerFromChoice(
  chooser: (req: NormalizedPermissionRequest) => Promise<PermissionResponseChoice>,
): PermissionHandler {
  return async (req, _ctx) => chooser(req);
}

export function createAcpHostRequestBridge(options: HostBridgeOptions = {}): AcpHostRequestBridge & { router: PermissionRouter; closeSession: (sessionId: string) => void } {
  const router = options.permissionRouter ?? new PermissionRouter(options.permissionTimeoutMs !== undefined ? { defaultTimeoutMs: options.permissionTimeoutMs } : {});

  const resolveBaseRootSet = (reqSessionId: string, info: { nativeSessionId: string; bindingId: string }): RootSetLike | readonly string[] => {
    if (options.getRootSet) return options.getRootSet(reqSessionId, info);
    if (options.rootSet !== undefined) return options.rootSet;
    return [];
  };

  const resolveChildCwd = (childId: string, info: { nativeSessionId: string; bindingId: string }): string | undefined => {
    if (options.getChildCwd) return options.getChildCwd(childId, info.nativeSessionId);
    return getChildCwdFromSubagentUpdates(info.nativeSessionId, childId);
  };

  const isChildRequest = (reqSessionId: string, info: { nativeSessionId: string; bindingId: string }): boolean => {
    return Boolean(reqSessionId && reqSessionId !== info.nativeSessionId);
  };

  const resolveFsTerminalCtx = (
    params: Record<string, unknown>,
    info: { nativeSessionId: string; bindingId: string },
  ): { ok: true; ctx: Record<string, unknown> } | { ok: false; error: { code: number; message: string; data: Record<string, unknown> } } => {
    const reqSessionId = typeof params.sessionId === 'string' && params.sessionId ? params.sessionId : info.nativeSessionId;
    const policy = options.getPolicy ? options.getPolicy(reqSessionId, info) : options.policy;
    const baseRs = resolveBaseRootSet(reqSessionId, info);
    const baseNorm = normalizeHostRootSet(baseRs);

    if (isChildRequest(reqSessionId, info)) {
      const explicitChildRs = options.getChildRoots?.(reqSessionId);
      const childCwd = explicitChildRs?.cwd ?? resolveChildCwd(reqSessionId, info);
      const derived = deriveChildEffectiveRootSet(baseNorm, childCwd, baseNorm.cwd);
      if (!derived.ok) {
        return {
          ok: false,
          error: {
            code: -32000,
            message: derived.message,
            data: { domainCode: 'POLICY_DENIED', reasonCode: derived.reasonCode, sessionId: reqSessionId },
          },
        };
      }
      const rs: RootSetLike = explicitChildRs
        ? { ...explicitChildRs, cwd: derived.effectiveCwd }
        : derived.rootSet;
      // Validate explicit child roots also never exceed parent roots
      const childNorm = normalizeHostRootSet(rs, derived.effectiveCwd);
      for (const r of [...(childNorm.read ?? []), ...(childNorm.write ?? [])]) {
        const allParent = [...(baseNorm.read ?? []), ...(baseNorm.write ?? []), ...baseNorm.roots];
        if (!allParent.some((pr) => rootsContain(pr, r))) {
          return {
            ok: false,
            error: { code: -32000, message: 'child root set escapes parent allowed roots', data: { domainCode: 'POLICY_DENIED', reasonCode: 'child_roots_exceed_parent' } },
          };
        }
      }
      return {
        ok: true,
        ctx: {
          rootSet: childNorm,
          sessionId: reqSessionId, // true requesting session id (child session gets child sessionId context)
          policy,
          ...(derived.effectiveCwd ? { cwd: derived.effectiveCwd } : {}),
          ...(options.callerScope !== undefined ? { callerScope: options.callerScope } : {}),
        },
      };
    }

    return {
      ok: true,
      ctx: {
        rootSet: baseNorm,
        sessionId: reqSessionId,
        ...(policy !== undefined ? { policy } : {}),
        ...(baseNorm.cwd !== undefined ? { cwd: baseNorm.cwd } : {}),
        ...(options.callerScope !== undefined ? { callerScope: options.callerScope } : {}),
      },
    };
  };

  const bridge: AcpHostRequestBridge & { router: PermissionRouter; closeSession: (sessionId: string) => void } = {
    router,
    closeSession: (sessionId: string) => {
      router.cancelAllForSession(sessionId);
    },

    onFsReadTextFile: async (params, info) => {
      if (!options.fsHandler) {
        throw RequestError.methodNotFound('fs/read_text_file (no fsHandler port configured)');
      }
      const resolved = resolveFsTerminalCtx(params as unknown as Record<string, unknown>, info);
      if (!resolved.ok) throw toWireFsError(resolved.error);
      const reply = await options.fsHandler('fs/read_text_file', params, resolved.ctx);
      if (reply.error) throw toWireFsError(reply.error);
      const content = (reply.result as { content?: unknown } | undefined)?.content;
      return { content: typeof content === 'string' ? content : '' };
    },

    onFsWriteTextFile: async (params, info) => {
      if (!options.fsHandler) {
        throw RequestError.methodNotFound('fs/write_text_file (no fsHandler port configured)');
      }
      const resolved = resolveFsTerminalCtx(params as unknown as Record<string, unknown>, info);
      if (!resolved.ok) throw toWireFsError(resolved.error);
      const reply = await options.fsHandler('fs/write_text_file', params, resolved.ctx);
      if (reply.error) throw toWireFsError(reply.error);
      return (reply.result && typeof reply.result === 'object' ? reply.result as Record<string, unknown> : {});
    },

    onTerminalRequest: async (method, params, info) => {
      if (!options.terminalHandler) {
        throw RequestError.methodNotFound(method);
      }
      const resolved = resolveFsTerminalCtx((params ?? {}) as Record<string, unknown>, info);
      if (!resolved.ok) throw toWireFsError(resolved.error);
      const reply = await options.terminalHandler(method, params, resolved.ctx);
      if (reply.error) throw toWireFsError(reply.error);
      return reply.result ?? {};
    },

    onPermissionRequest: async (params: RequestPermissionRequest, info) => {
      const requestId = info.requestId || `perm_${Date.now()}`;
      const reqSessionId = typeof params.sessionId === 'string' && params.sessionId ? params.sessionId : info.nativeSessionId;
      const normalized = normalizeAcpPermissionRequest(params, requestId, reqSessionId);
      normalized.nativeSessionId = info.nativeSessionId;

      const handler: PermissionHandler = options.permissionHandler
        ? options.permissionHandler
        : options.autoAllowOnceByDefault
          ? async (r) => autoSelectAllowOnceChoice(r.options)
          : async () => ({ outcome: 'cancelled' as const });

      return router.route(normalized, handler, {
        bindingId: info.bindingId,
        signal: info.signal, // SDK per-request signal aborts on $/cancel_request from agent
        ...(options.permissionTimeoutMs !== undefined ? { timeoutMs: options.permissionTimeoutMs } : {}),
      });
    },
  };

  return bridge;
}

export function installAcpHostBridge(options: HostBridgeOptions = {}): ReturnType<typeof createAcpHostRequestBridge> {
  const bridge = createAcpHostRequestBridge(options);
  registerAcpHostRequestBridge(bridge);
  return bridge;
}

export function uninstallAcpHostBridge(): void {
  registerAcpHostRequestBridge(null);
}
