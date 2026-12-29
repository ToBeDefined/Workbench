import { poolControlSpecs } from '@wb/contracts/control/pool';
import type { ControlMethodSpec, ControlRouter } from '@wb/contracts/control/core';
import type { PoolControlServiceLike } from '@wb/workspace/pool/ftc-worktree-provider';

export { createPoolControlService } from '@wb/workspace/pool/ftc-worktree-provider';
export type { PoolControlServiceLike } from '@wb/workspace/pool/ftc-worktree-provider';

export function resolvePoolControlService(ctx: Record<string, unknown>): PoolControlServiceLike | undefined {
  const direct = ctx.pool as PoolControlServiceLike | undefined;
  if (direct && typeof direct.list === 'function') return direct;
  const nested = (direct as unknown as { service?: PoolControlServiceLike; control?: PoolControlServiceLike } | undefined);
  if (nested?.service && typeof nested.service.list === 'function') return nested.service;
  if (nested?.control && typeof nested.control.list === 'function') return nested.control;
  return undefined;
}

function normalizeForSpecResponse(res: unknown): Record<string, unknown> {
  if (res !== null && typeof res === 'object' && !Array.isArray(res)) return res as Record<string, unknown>;
  if (Array.isArray(res)) return { ok: true, slots: res, items: res };
  return { ok: res !== false, value: res ?? null };
}

async function dispatchPoolMethod(
  method: string,
  req: Record<string, unknown>,
  pool: PoolControlServiceLike | undefined,
): Promise<Record<string, unknown>> {
  if (!pool) {
    throw new Error(`ctx.pool (PoolRuntime) is not injected on daemon context; cannot serve ${method}`);
  }
  switch (method) {
    case 'pool.list':
      return normalizeForSpecResponse(await pool.list(req));
    case 'pool.import':
      return normalizeForSpecResponse(await pool.import(req));
    case 'pool.admit':
      return normalizeForSpecResponse(await pool.admit(req));
    case 'pool.disable':
      if (req.quarantine === true && typeof pool.quarantine === 'function') {
        return normalizeForSpecResponse(await pool.quarantine({ slotId: req.slotId, reason: req.reason }));
      }
      return normalizeForSpecResponse(await pool.disable(req));
    case 'pool.drain':
      if (req.undrain === true && typeof pool.undrain === 'function') {
        return normalizeForSpecResponse(await pool.undrain({ slotId: req.slotId }));
      }
      return normalizeForSpecResponse(await pool.drain(req));
    case 'pool.reconcile':
      return normalizeForSpecResponse(await pool.reconcile(req));
    case 'pool.inspect':
      return normalizeForSpecResponse(await pool.inspect(req));
    default:
      throw new Error(`Unsupported pool control method '${method}'`);
  }
}

/**
 * Auto-discovered route module for pool.* control specs.
 * Like routes/data.ts before M3-DMN-01: only mounts when ctx.pool (or ctx.forcePoolRouteRegistration) is provided,
 * so startDaemon registry/router method parity stays intact until M3-DMN-01 merges poolControlSpecs into registry.ts
 * and injects ctx.pool in composition. Every method is mounted strictly via router.register(spec, handler).
 */
export function register(router: ControlRouter, ctx: Record<string, unknown>): void {
  const pool = resolvePoolControlService(ctx);
  if (!pool && ctx.forcePoolRouteRegistration !== true) return;

  const specs = Object.values(poolControlSpecs) as ControlMethodSpec[];
  for (const spec of specs) {
    router.register(spec, async (req) => {
      return dispatchPoolMethod(spec.name, (req ?? {}) as Record<string, unknown>, resolvePoolControlService(ctx) ?? pool);
    });
  }
}
