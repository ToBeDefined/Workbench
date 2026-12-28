import { ContextStrategySchema, type ContextStrategy, type HandoffKind } from '@wb/context/capsule-types';
import {
  SUPPORTED_CONTEXT_STRATEGIES,
  selectContextStrategy,
  type NativeBindingForRetire,
  type SelectContextStrategyResult,
} from '@wb/context/retire-policy';

export type { ContextStrategy } from '@wb/context/capsule-types';
export { SUPPORTED_CONTEXT_STRATEGIES, selectContextStrategy };

export type SwitchStrategyInputKind = ContextStrategy | 'auto';

export interface DecideSwitchStrategyInput {
  targetDriverKind: string;
  strategy?: string;
  oldBinding?: (NativeBindingForRetire & { driverKind?: string }) | undefined;
  currentContextBoundarySeq?: number;
  nativePersistenceAvailable?: boolean;
  nativeForkAvailable?: boolean;
  sameRunner?: boolean;
  forkRequested?: boolean;
  explicitForeignImport?: boolean;
  sourceHarness?: string;
  foreignImportSupported?: boolean;
}

export interface SwitchStrategyDecision {
  strategy: ContextStrategy;
  reason: string;
  needsCapsule: boolean;
  handoffKind: HandoffKind;
  resumeNative: boolean;
  useNativeFork: boolean;
}

export function strategyNeedsCapsule(strategy: ContextStrategy): boolean {
  return (
    strategy === 'structured_capsule_delta' ||
    strategy === 'fresh_from_capsule' ||
    strategy === 'portable_capsule' ||
    strategy === 'foreign_import_to_omp'
  );
}

export function handoffKindForStrategy(strategy: ContextStrategy): HandoffKind {
  if (strategy === 'structured_capsule_delta') return 'delta';
  if (strategy === 'native_fork') return 'fork_prefix';
  return 'full_summary';
}

function sameHarnessFamily(a: string | undefined, b: string): boolean {
  if (!a) return false;
  if (a === b) return true;
  const isOmpA = a.startsWith('omp');
  const isOmpB = b.startsWith('omp');
  if (isOmpA || isOmpB) return isOmpA && isOmpB;
  return false;
}

export function decideSwitchStrategy(input: DecideSwitchStrategyInput): SwitchStrategyDecision {
  const requested = input.strategy;
  const old = input.oldBinding;
  const isSameHarness = sameHarnessFamily(old?.driverKind, input.targetDriverKind);

  let strategy: ContextStrategy;
  let reason: string;

  if (requested && requested !== 'auto') {
    const parsed = ContextStrategySchema.safeParse(requested);
    if (!parsed.success) {
      throw Object.assign(new Error(`unknown context strategy '${requested}'`), { code: 'INVALID_INPUT' });
    }
    strategy = parsed.data;
    reason = 'explicit_strategy_requested';
    if (strategy === 'native_continue' && (!isSameHarness || !old)) {
      throw Object.assign(new Error('native_continue requires same harness and an existing binding'), { code: 'INVALID_INPUT' });
    }
    if (strategy === 'native_resume_or_load' && (!isSameHarness || !old)) {
      // Cross-harness explicit native resume has no shared native session -> fall back safely to capsule
      strategy = 'fresh_from_capsule';
      reason = 'cross_harness_resume_fallback_to_capsule';
    }
  } else {
    const auto: SelectContextStrategyResult = selectContextStrategy({
      ...(old !== undefined ? { binding: old } : {}),
      ...(input.currentContextBoundarySeq !== undefined ? { currentContextBoundarySeq: input.currentContextBoundarySeq } : {}),
      isSameHarness,
      sameRunner: input.sameRunner ?? true,
      nativePersistenceAvailable: input.nativePersistenceAvailable ?? (typeof old?.nativeSessionId === 'string' && old.nativeSessionId.length > 0),
      nativeForkAvailable: input.nativeForkAvailable ?? false,
      forkRequested: input.forkRequested ?? false,
      explicitForeignImport: input.explicitForeignImport ?? false,
      foreignImportSupported: input.foreignImportSupported ?? false,
      ...(input.sourceHarness !== undefined ? { sourceHarness: input.sourceHarness } : {}),
    });
    strategy = auto.strategy;
    reason = auto.reason;
    // When there is no prior binding, resume_native has nothing to resume -> fresh_from_capsule.
    if (!old && (strategy === 'native_resume_or_load' || strategy === 'native_continue')) {
      strategy = 'fresh_from_capsule';
      reason = 'no_previous_binding_fresh_capsule';
    }
  }

  const resumeNative = strategy === 'native_resume_or_load' || strategy === 'native_continue';
  const useNativeFork = strategy === 'native_fork';
  const needsCapsule = useNativeFork ? false : strategyNeedsCapsule(strategy);
  return {
    strategy,
    reason,
    needsCapsule,
    handoffKind: handoffKindForStrategy(strategy),
    resumeNative,
    useNativeFork,
  };
}
