export interface ReconnectMachineOptions {
  baseDelayMs?: number | undefined;
  maxDelayMs?: number | undefined;
  jitterRatio?: number | undefined;
  maxAttempts?: number | undefined;
  randomFn?: (() => number) | undefined;
}

export type ReconnectStatus = 'idle' | 'connecting' | 'connected' | 'backing_off' | 'exhausted' | 'disconnected';

export interface ReconnectState {
  status: ReconnectStatus;
  attempt: number;
  failures: number;
  nextDelayMs: number | null;
  canConnect: boolean;
}

export type ReconnectEventType = 'connect_requested' | 'connected' | 'disconnected' | 'attempt_failed' | 'reset';

export interface ReconnectEvent {
  type: ReconnectEventType | string;
  reason?: string | undefined;
  expected?: boolean | undefined;
  intentional?: boolean | undefined;
}

export interface ReconnectEffect {
  type: string;
  afterMs?: number | undefined;
  attempt?: number | undefined;
  reason?: string | undefined;
}

export interface ReconnectTransition {
  state: ReconnectState;
  effects: ReconnectEffect[];
}

export interface ReconnectMachine {
  readonly options: Required<Pick<ReconnectMachineOptions, 'baseDelayMs' | 'maxDelayMs' | 'jitterRatio'>> & ReconnectMachineOptions;
  initialState(): ReconnectState;
  readonly initial: ReconnectState;
  reduce(state: ReconnectState, event: ReconnectEvent): ReconnectTransition;
  computeDelay(failureNumber: number): number;
}

export function computeReconnectDelay(failureNumber: number, options: ReconnectMachineOptions = {}): number {
  const baseDelayMs = options.baseDelayMs ?? 250;
  const maxDelayMs = options.maxDelayMs ?? 15_000;
  const jitterRatio = options.jitterRatio ?? 0.2;
  const raw = Math.min(maxDelayMs, baseDelayMs * Math.pow(2, Math.max(0, failureNumber - 1)));
  if (jitterRatio <= 0) return Math.round(raw);
  const rnd = options.randomFn ? options.randomFn() : Math.random();
  const factor = 1 + (rnd * 2 - 1) * jitterRatio;
  return Math.max(0, Math.min(maxDelayMs, Math.round(raw * factor)));
}

function makeTransition(state: ReconnectState, effects: ReconnectEffect[]): ReconnectTransition {
  const t: ReconnectTransition = { state, effects };
  // Non-enumerable iterable protocol so both `{ state, effects }` and `const [s, e]` destructuring work.
  Object.defineProperty(t, Symbol.iterator, {
    enumerable: false,
    value: function* iter() {
      yield state;
      yield effects;
    },
  });
  return t;
}

export function reduceReconnectState(state: ReconnectState, event: ReconnectEvent, options: ReconnectMachineOptions = {}): ReconnectTransition {
  const machine = createReconnectMachine(options);
  return machine.reduce(state, event);
}

export function createReconnectMachine(options: ReconnectMachineOptions = {}): ReconnectMachine {
  const baseDelayMs = options.baseDelayMs ?? 250;
  const maxDelayMs = options.maxDelayMs ?? 15_000;
  const jitterRatio = options.jitterRatio ?? 0.2;
  const maxAttempts = options.maxAttempts;
  const randomFn = options.randomFn;

  const computeDelay = (failureNumber: number): number =>
    computeReconnectDelay(failureNumber, { baseDelayMs, maxDelayMs, jitterRatio, ...(randomFn ? { randomFn } : {}) });

  const initialState = (): ReconnectState => ({
    status: 'idle',
    attempt: 0,
    failures: 0,
    nextDelayMs: null,
    canConnect: true,
  });

  const reduce = (inputState: ReconnectState, event: ReconnectEvent): ReconnectTransition => {
    const s: ReconnectState = inputState
      ? {
          status: inputState.status ?? 'idle',
          attempt: inputState.attempt ?? inputState.failures ?? 0,
          failures: inputState.failures ?? inputState.attempt ?? 0,
          nextDelayMs: inputState.nextDelayMs ?? null,
          canConnect: inputState.canConnect ?? (inputState.status === 'idle' || inputState.status === undefined),
        }
      : initialState();

    switch (event.type) {
      case 'connect_requested': {
        if (s.status === 'connected' || s.status === 'connecting') {
          return makeTransition({ ...s }, []);
        }
        const next: ReconnectState = { ...s, status: 'connecting', canConnect: false, nextDelayMs: null };
        return makeTransition(next, [{ type: 'connect', attempt: s.failures + 1 }]);
      }

      case 'connected': {
        const next: ReconnectState = { status: 'connected', attempt: 0, failures: 0, nextDelayMs: null, canConnect: false };
        return makeTransition(next, []);
      }

      case 'disconnected': {
        if (event.expected === true || event.intentional === true) {
          const next: ReconnectState = { status: 'disconnected', attempt: 0, failures: 0, nextDelayMs: null, canConnect: true };
          return makeTransition(next, []);
        }
        const nextFailures = s.status === 'connected' || s.status === 'connecting' || s.status === 'idle' ? Math.max(1, s.failures + 1) : s.failures + 1;
        if (maxAttempts !== undefined && nextFailures > maxAttempts) {
          const next: ReconnectState = { status: 'exhausted', attempt: nextFailures, failures: nextFailures, nextDelayMs: null, canConnect: false };
          return makeTransition(next, [{ type: 'exhausted', reason: event.reason }]);
        }
        const delay = computeDelay(nextFailures);
        const next: ReconnectState = {
          status: 'backing_off',
          attempt: nextFailures,
          failures: nextFailures,
          nextDelayMs: delay,
          canConnect: false,
        };
        return makeTransition(next, [{ type: 'schedule_connect', afterMs: delay, attempt: nextFailures }]);
      }

      case 'attempt_failed': {
        const nextFailures = s.failures + 1;
        if (maxAttempts !== undefined && nextFailures > maxAttempts) {
          const next: ReconnectState = { status: 'exhausted', attempt: nextFailures, failures: nextFailures, nextDelayMs: null, canConnect: false };
          return makeTransition(next, [{ type: 'exhausted', reason: event.reason }]);
        }
        const delay = computeDelay(nextFailures);
        const next: ReconnectState = {
          status: 'backing_off',
          attempt: nextFailures,
          failures: nextFailures,
          nextDelayMs: delay,
          canConnect: false,
        };
        return makeTransition(next, [{ type: 'schedule_connect', afterMs: delay, attempt: nextFailures }]);
      }

      case 'reset': {
        const next = initialState();
        return makeTransition(next, [{ type: 'cancel_scheduled_connect' }]);
      }

      default:
        return makeTransition({ ...s }, []);
    }
  };

  return {
    options: { baseDelayMs, maxDelayMs, jitterRatio, ...(options.maxAttempts !== undefined ? { maxAttempts } : {}), ...(options.randomFn ? { randomFn } : {}) },
    initialState,
    initial: initialState(),
    reduce,
    computeDelay,
  };
}
