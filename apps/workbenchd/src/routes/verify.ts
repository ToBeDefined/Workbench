import { verifyControlSpecs } from '@wb/contracts/control/verify';
import { workflowControlSpecs } from '@wb/contracts/control/registry';
import type { ControlMethodSpec, ControlRouter } from '@wb/contracts/control/core';
import type { VerifyRunSpec } from '@wb/contracts/verification';
import type { M3Services } from '../composition-m3.js';

function jsonSafe<T>(v: T): T {
  return JSON.parse(JSON.stringify(v ?? null)) as T;
}

/**
 * Auto-discovered route module for verify / device / evidence / project-detect and workflow control specs.
 * All handlers go through router.register(spec, handler) so ControlRouter enforces requiredScope + Zod req/res schemas.
 */
export function register(router: ControlRouter, ctx: Record<string, unknown>): void {
  const m3 = ctx.m3Services as M3Services | undefined;
  if (!m3 && ctx.forceVerifyRouteRegistration !== true) return;
  if (!m3) throw new Error('routes/verify.ts requires ctx.m3Services');

  const verifyHandlers: Record<string, (req: Record<string, unknown>) => unknown | Promise<unknown>> = {
    'project.detect': (req) => {
      const r = req as { repoRoot: string; refresh?: boolean | undefined };
      return m3.projectDetect(r.repoRoot, r.refresh);
    },
    'verify.start': (req) => m3.verifyService.start((req as { spec: VerifyRunSpec }).spec),
    'verify.status': (req) => m3.verifyService.status((req as { runId: string }).runId),
    'device.list': (req) => {
      const r = req as { platform?: string | undefined; poolId?: string | undefined };
      return m3.verifyService.listDevices({ platform: r.platform, poolId: r.poolId });
    },
    'device.lease': (req) => {
      const r = req as { requirement: Record<string, unknown>; taskId?: string | undefined; runId?: string | undefined; ttlMs?: number | undefined };
      return m3.verifyService.leaseDevice(r);
    },
    'device.release': (req) => {
      const r = req as { leaseId: string; fencingToken?: number | undefined; finalState?: string | undefined; reason?: string | undefined };
      return m3.verifyService.releaseDevice(r);
    },
    'evidence.list': (req) => {
      const r = req as {
        taskId?: string | undefined;
        workUnitId?: string | undefined;
        gateId?: string | undefined;
        treeHash?: string | undefined;
        limit?: number | undefined;
      };
      return m3.verifyService.listEvidence({
        ...(r.taskId !== undefined ? { taskId: r.taskId } : {}),
        ...(r.workUnitId !== undefined ? { workUnitId: r.workUnitId } : {}),
        ...(r.gateId !== undefined ? { gateId: r.gateId } : {}),
        ...(r.treeHash !== undefined ? { treeHash: r.treeHash } : {}),
        limit: r.limit ?? 100,
      });
    },
  };

  const workflowHandlers: Record<string, (req: Record<string, unknown>) => unknown | Promise<unknown>> = {
    'workflow.start': (req) =>
      m3.workflowManager.start(
        req as unknown as Parameters<M3Services['workflowManager']['start']>[0],
      ),
    'workflow.status': (req) => jsonSafe(m3.workflowManager.status((req as { runId: string }).runId)),
    'workflow.pause': (req) => {
      const r = req as { runId: string; reason?: string | undefined };
      return m3.workflowManager.pause(r.runId, r.reason);
    },
    'workflow.resume': (req) => {
      const r = req as { runId: string; reason?: string | undefined };
      return m3.workflowManager.resume(r.runId, r.reason);
    },
    'workflow.cancel': (req) => {
      const r = req as { runId: string; reason?: string | undefined };
      return m3.workflowManager.cancel(r.runId, r.reason);
    },
    'workflow.subscribe': (req) => m3.workflowManager.subscribe((req as { runId: string }).runId),
    'workflow.reportOutcome': async (req) => {
      const r = req as unknown as Parameters<M3Services['handleOutcomeReport']>[0];
      return m3.handleOutcomeReport(r);
    },
  };

  for (const spec of Object.values(verifyControlSpecs) as ControlMethodSpec[]) {
    const h = verifyHandlers[spec.name];
    if (!h) throw new Error(`routes/verify.ts missing handler for spec ${spec.name}`);
    router.register(spec, (async (req: unknown) => h(req as Record<string, unknown>)) as never);
  }

  for (const spec of Object.values(workflowControlSpecs) as ControlMethodSpec[]) {
    const h = workflowHandlers[spec.name];
    if (!h) throw new Error(`routes/verify.ts missing handler for spec ${spec.name}`);
    router.register(spec, (async (req: unknown) => h(req as Record<string, unknown>)) as never);
  }
}
