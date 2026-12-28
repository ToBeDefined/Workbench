import type { DomainError } from '@wb/contracts/errors';
import type { DomainEvent } from '@wb/contracts/events';
import type { Clock } from '@wb/contracts/clock';
import type { KernelState } from './state.js';

export interface EffectIntent {
  kind: string;
  lane: string;
  dedupeKey: string;
  runId?: string;
  workUnitId?: string;
  generation?: number;
  logicalTurnKey?: string;
  notBeforeMs?: number;
  payload: Record<string, unknown>;
}

export type DecisionResult =
  | { ok: true; events: DomainEvent[]; effects: EffectIntent[] }
  | { ok: false; error: DomainError };

export interface EffectResult {
  ok: boolean;
  output?: unknown;
  errorCode?: string;
  errorMessage?: string;
  reasonCode?: string;
  retryable?: boolean;
  /** Optional domain command to feed back into Kernel on completion. */
  command?: {
    type: string;
    payload: Record<string, unknown>;
  };
}

export type EffectHandler = (effect: EffectIntent & { outboxId?: string; attempts?: number }, signal: AbortSignal) => Promise<EffectResult>;

export interface OutboxItemLike {
  id: string;
  lane: string;
  kind: string;
  generation: number;
  dedupeKey: string;
  payload: unknown;
  attempts: number;
  notBefore: number;
  runId?: string | null;
  workUnitId?: string | null;
}

export interface OutboxSourcePort {
  claim(opts: { lane: string; workerId: string; limit: number; leaseMs: number; now: number }): OutboxItemLike[];
  complete?(id: string, leaseOwner: string, expectedGeneration?: number): unknown;
  fail?(opts: { id: string; leaseOwner: string; expectedGeneration?: number; error: string; retryable?: boolean }): unknown;
  release?(id: string, leaseOwner: string): unknown;
}

export interface CommitCommandCallback {
  (envelope: { commandId: string; type: string; payload: Record<string, unknown>; issuedAt: number; principal: string }): Promise<unknown> | unknown;
}

export interface TaskKernel {
  decide(state: KernelState, command: unknown): DecisionResult;
  project(state: KernelState, event: DomainEvent): KernelState;
}

export type { Clock, DomainEvent, DomainError };
