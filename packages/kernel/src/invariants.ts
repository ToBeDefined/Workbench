import { findDependencyCycle } from '@wb/contracts/plan';
import { isTerminalRunStatus, type KernelState } from './state.js';

export function checkInvariants(state: KernelState): string[] {
  const violations: string[] = [];

  // 1. At most one active attempt per workUnit
  const activeByWu = new Map<string, number>();
  for (const a of state.attempts.values()) {
    if (a.status === 'running' || a.status === 'queued') {
      activeByWu.set(a.workUnitId, (activeByWu.get(a.workUnitId) ?? 0) + 1);
    }
  }
  for (const [wuId, count] of activeByWu) {
    if (count > 1) violations.push(`workUnit ${wuId} has ${count} active attempts (>1)`);
  }

  // 2. No negative remaining budget
  for (const b of state.budgets.values()) {
    if (b.spentCostUsd < 0 || b.reservedCostUsd < 0) {
      violations.push(`budget ${b.taskId} has negative spent/reserved cost`);
    }
    if (b.maxCostUsd !== undefined && b.maxCostUsd - (b.spentCostUsd + b.reservedCostUsd) < -1e-6) {
      violations.push(`budget ${b.taskId} remaining cost is negative`);
    }
    if (b.maxTokens !== undefined && b.maxTokens - b.spentTokens < 0) {
      violations.push(`budget ${b.taskId} remaining tokens is negative`);
    }
    if (b.maxTurns !== undefined && b.maxTurns - b.usedTurns < 0) {
      violations.push(`budget ${b.taskId} remaining turns is negative (${b.usedTurns}/${b.maxTurns})`);
    }
  }

  // 3. Terminal runs have no running/queued attempts
  for (const r of state.runs.values()) {
    if (!isTerminalRunStatus(r.status)) continue;
    for (const a of state.attempts.values()) {
      if (a.runId === r.id && (a.status === 'running' || a.status === 'queued')) {
        violations.push(`terminal run ${r.id} (${r.status}) still has active attempt ${a.id}`);
      }
    }
  }

  for (const plan of state.plans.values()) {
    if (plan.planVersion < 1) violations.push(`plan ${plan.taskId} has invalid planVersion ${plan.planVersion}`);
    const ids = new Set<string>();
    for (const u of plan.units) {
      if (ids.has(u.id)) violations.push(`plan ${plan.taskId} has duplicate unit id ${u.id}`);
      ids.add(u.id);
    }
    for (const u of plan.units) {
      for (const d of u.dependsOn) {
        if (!ids.has(d)) violations.push(`plan ${plan.taskId} unit ${u.id} depends on missing unit ${d}`);
      }
    }
    const cycle = findDependencyCycle(plan.units);
    if (cycle) violations.push(`plan ${plan.taskId} dependency cycle: ${cycle.join('->')}`);
  }

  return violations;
}

export function assertInvariants(state: KernelState): void {
  const v = checkInvariants(state);
  if (v.length > 0) {
    throw new Error(`Kernel invariant violation: ${v.join('; ')}`);
  }
}
