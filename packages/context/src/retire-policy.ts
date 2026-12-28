import { ContextStrategySchema, type ContextStrategy } from './capsule-types.js';

export type { ContextStrategy } from './capsule-types.js';

export const SUPPORTED_CONTEXT_STRATEGIES: readonly ContextStrategy[] = Object.freeze([
  'native_continue',
  'native_resume_or_load',
  'native_fork',
  'foreign_import_to_omp',
  'structured_capsule_delta',
  'fresh_from_capsule',
]);

export interface NativeBindingForRetire {
  status?: string;
  lastRunOrdinal?: number;
  lastDeliveredEventSeq?: number;
  lastCoveredSeq?: number;
  lastSeenEventSeq?: number;
  lastNativeSeq?: number;
  nativeSessionId?: string;
  driverKind?: string;
  bindingId?: string;
}

export type CompactionLikeEvent = number | { ordinal?: number; seq?: number; eventSeq?: number; nativeSeq?: number; type?: string };

function ordinalOf(e: CompactionLikeEvent): number {
  if (typeof e === 'number') return Number.isFinite(e) ? e : 0;
  if (!e || typeof e !== 'object') return 0;
  return e.ordinal ?? e.eventSeq ?? e.seq ?? e.nativeSeq ?? 0;
}

export interface ShouldRetireInput {
  binding: NativeBindingForRetire;
  currentContextBoundarySeq?: number;
  compactionEvents?: readonly CompactionLikeEvent[];
}

/**
 * Returns true when the native binding should no longer be resumed/continued on its old native branch:
 *  - already status='retired'; OR
 *  - currentContextBoundarySeq has advanced past the binding's last covered seq cursor; OR
 *  - a compaction event ordinal > binding.lastRunOrdinal crossed its last-run ordinal.
 */
export function shouldRetireNativeBinding(input: ShouldRetireInput): boolean {
  const b = input?.binding;
  if (!b) return true;
  if (b.status === 'retired') return true;

  const lastRunOrdinal = b.lastRunOrdinal ?? b.lastCoveredSeq ?? b.lastDeliveredEventSeq ?? b.lastSeenEventSeq ?? 0;
  const lastCoveredSeq = b.lastCoveredSeq ?? b.lastDeliveredEventSeq ?? lastRunOrdinal;
  const boundary = input.currentContextBoundarySeq ?? 0;

  if (boundary > 0 && boundary > lastCoveredSeq) return true;

  for (const e of input.compactionEvents ?? []) {
    if (ordinalOf(e) > lastRunOrdinal) return true;
  }
  return false;
}

export interface SelectContextStrategyInput {
  binding?: NativeBindingForRetire;
  currentContextBoundarySeq?: number;
  compactionEvents?: readonly CompactionLikeEvent[];
  isSameBinding?: boolean;
  isSameHarness?: boolean;
  sameRunner?: boolean;
  nativePersistenceAvailable?: boolean;
  nativeForkAvailable?: boolean;
  forkRequested?: boolean;
  explicitForeignImport?: boolean;
  foreignImportSupported?: boolean;
  sourceHarness?: string;
}

export interface SelectContextStrategyResult {
  strategy: ContextStrategy;
  reason: string;
}

/** Strategy selection aligned with architecture §8.4 ContextStrategy matrix (all 6 canonical names). */
export function selectContextStrategy(input: SelectContextStrategyInput = {}): SelectContextStrategyResult {
  if (input.binding && shouldRetireNativeBinding({
    binding: input.binding,
    ...(input.currentContextBoundarySeq !== undefined ? { currentContextBoundarySeq: input.currentContextBoundarySeq } : {}),
    ...(input.compactionEvents !== undefined ? { compactionEvents: input.compactionEvents } : {}),
  })) {
    return { strategy: ContextStrategySchema.parse('fresh_from_capsule'), reason: 'binding_retired_by_boundary_or_compaction' };
  }

  if (input.isSameBinding === true) {
    return { strategy: ContextStrategySchema.parse('native_continue'), reason: 'same_active_binding' };
  }
  if (input.forkRequested === true && input.nativeForkAvailable !== false) {
    return { strategy: ContextStrategySchema.parse('native_fork'), reason: 'explicit_fork_supported' };
  }
  if (input.isSameHarness === true && input.sameRunner !== false && input.nativePersistenceAvailable !== false) {
    return { strategy: ContextStrategySchema.parse('native_resume_or_load'), reason: 'same_harness_persistent_session' };
  }
  if (input.explicitForeignImport === true && input.sourceHarness === 'claude' && input.foreignImportSupported !== false) {
    return { strategy: ContextStrategySchema.parse('foreign_import_to_omp'), reason: 'explicit_claude_foreign_import' };
  }
  return { strategy: ContextStrategySchema.parse('structured_capsule_delta'), reason: 'cross_harness_default_capsule' };
}

export const decideContextStrategy = selectContextStrategy;
