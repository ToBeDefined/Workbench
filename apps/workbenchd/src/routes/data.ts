import { dataControlSpecs } from '@wb/contracts/control/data';
import type { ControlMethodSpec, ControlRouter } from '@wb/contracts/control/core';
import { sweepRetention, purgeTaskSoftData, type LifecyclePolicy, type UnlinkOwnerPort } from '@wb/storage/lifecycle/retention';
import { assessCapacity } from '@wb/storage/lifecycle/watermarks';
import { createConsistentSnapshot } from '@wb/storage/lifecycle/backup';
import { verifyAndStageRestore } from '@wb/storage/lifecycle/restore-verify';
import { archiveAndPruneEvents } from '@wb/storage/lifecycle/retention';

export interface LifecycleServicePort {
  status?: (input?: unknown) => unknown | Promise<unknown>;
  sweep?: (input?: { dryRun?: boolean }) => unknown | Promise<unknown>;
  archive?: (input?: { olderThanMs?: number }) => unknown | Promise<unknown>;
  backup?: (input?: unknown) => unknown | Promise<unknown>;
  verifyRestore?: (input: { snapshotDir: string; targetDir: string; verifyArtifactHashes?: 'all' | 'size' | 'sample' }) => unknown | Promise<unknown>;
  purge?: (input: { taskId: string; confirm: true }) => unknown | Promise<unknown>;
}

interface LifecycleBundleLike {
  db: Parameters<typeof sweepRetention>[0]['db'];
  cas?: unknown;
  stateDir?: string;
  archiveDir?: string;
  artifactsDir?: string;
  outDir?: string;
  policy?: Partial<LifecyclePolicy>;
  unlinkOwnerInTx?: UnlinkOwnerPort;
}

function asBundle(lifecycle: LifecycleServicePort | undefined): LifecycleBundleLike | undefined {
  if (lifecycle && typeof (lifecycle as unknown as { db?: unknown }).db === 'object' && (lifecycle as unknown as { db?: { prepare?: unknown } }).db && typeof (lifecycle as unknown as { db: { prepare?: unknown } }).db.prepare === 'function') {
    return lifecycle as unknown as LifecycleBundleLike;
  }
  return undefined;
}

/**
 * Auto-discovered route module for data.* specs.
 *
 * Until M3-DMN-01 merges dataControlSpecs into control/registry.ts and injects ctx.lifecycle, skip route
 * registration so startDaemon registry parity is never violated. When ctx.lifecycle is present (injected by
 * composition or provided in unit tests) every dataControlSpec is mounted via router.register(spec, handler).
 */
export function register(router: ControlRouter, ctx: Record<string, unknown>): void {
  const lifecycle = ctx.lifecycle as LifecycleServicePort | undefined;
  if (!lifecycle && ctx.forceDataRouteRegistration !== true) return;

  const bundle = asBundle(lifecycle);

  const callMethod = async (methodName: keyof LifecycleServicePort, req: unknown): Promise<unknown> => {
    if (lifecycle && typeof lifecycle[methodName] === 'function') {
      return (lifecycle[methodName] as (input?: unknown) => unknown | Promise<unknown>)(req);
    }
    if (!bundle) throw new Error(`ctx.lifecycle does not provide method '${String(methodName)}' and is not a lifecycle resource bundle`);
    const policy = bundle.policy;
    switch (methodName) {
      case 'status':
        return {
          ok: true,
          capacity: assessCapacity({ db: bundle.db, artifactsDir: bundle.artifactsDir ?? bundle.stateDir ?? '', watchDir: bundle.artifactsDir ?? bundle.stateDir ?? '', ...(policy ? { policy } : {}) }),
        };
      case 'sweep':
        return sweepRetention({ db: bundle.db, dryRun: Boolean((req as { dryRun?: boolean } | undefined)?.dryRun), ...(policy ? { policy } : {}), ...(bundle.unlinkOwnerInTx ? { unlinkOwnerInTx: bundle.unlinkOwnerInTx } : {}) });
      case 'archive':
        return archiveAndPruneEvents({ db: bundle.db, archiveDir: bundle.archiveDir ?? `${bundle.stateDir ?? ''}/archive`, ...(policy ? { policy } : {}), ...((req as { olderThanMs?: number })?.olderThanMs !== undefined ? { olderThanMs: (req as { olderThanMs: number }).olderThanMs } : {}) });
      case 'backup':
        return createConsistentSnapshot({
          db: bundle.db,
          stateDir: bundle.stateDir ?? '',
          artifactsDir: bundle.artifactsDir ?? '',
          ...(bundle.outDir ? { outDir: bundle.outDir } : {}),
          ...(policy ? { keepGenerations: policy.poolRollingKeepCount } : {}),
        });
      case 'verifyRestore':
        return verifyAndStageRestore(req as { snapshotDir: string; targetDir: string; verifyArtifactHashes?: 'all' | 'size' | 'sample' });
      case 'purge':
        return purgeTaskSoftData(bundle.db, req as { taskId: string; confirm: true });
      default:
        throw new Error(`unsupported lifecycle method '${String(methodName)}'`);
    }
  };

  const handlers: Record<string, (req: never, rctx?: unknown) => unknown> = {
    'data.status': () => callMethod('status', {}),
    'data.sweep': (req) => callMethod('sweep', req),
    'data.archive': (req) => callMethod('archive', req),
    'data.backup': () => callMethod('backup', {}),
    'data.verifyRestore': (req) => callMethod('verifyRestore', req),
    'data.purge': (req) => callMethod('purge', req),
  };

  const specs: Record<string, ControlMethodSpec> = (ctx.dataControlSpecs as Record<string, ControlMethodSpec> | undefined) ?? dataControlSpecs;
  for (const spec of Object.values(specs)) {
    const h = handlers[spec.name];
    if (!h) throw new Error(`routes/data.ts missing handler for spec ${spec.name}`);
    router.register(spec, h as never);
  }
}
