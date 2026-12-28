import type { AttemptRecord, KernelState } from './state.js';
import { isTerminalRunStatus } from './state.js';

export function activeAttemptsForWorkUnit(state: KernelState, workUnitId: string): AttemptRecord[] {
  return [...state.attempts.values()].filter((a) => a.workUnitId === workUnitId && (a.status === 'running' || a.status === 'queued'));
}

export function activeAttemptsForRun(state: KernelState, runId: string): AttemptRecord[] {
  return [...state.attempts.values()].filter((a) => a.runId === runId && (a.status === 'running' || a.status === 'queued'));
}

export function nextGenerationForRun(state: KernelState, runId: string): number {
  const r = state.runs.get(runId);
  return r ? r.generation : 1;
}

export function canStartAttemptForRun(state: KernelState, runId: string): boolean {
  const r = state.runs.get(runId);
  return Boolean(r && !isTerminalRunStatus(r.status) && r.status !== 'cancelling');
}
