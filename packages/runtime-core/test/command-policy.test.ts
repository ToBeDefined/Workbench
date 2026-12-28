import { describe, expect, it } from 'vitest';
import {
  resolveDelivery,
  unattendedSteerAllowed,
  decideForkPolicy,
  type TurnDeliveryState,
  type DeliveryDecision,
  type TurnPhase,
} from '../src/command-policy.js';

const baseCaps: TurnDeliveryState['capabilities'] = {
  activeSteering: 'native',
  queuedFollowUp: true,
  queuedMessagesNative: true,
  interrupt: 'immediate',
  nativeFork: 'whole',
};

function makeState(phase: TurnPhase, overrides: Partial<TurnDeliveryState> = {}, caps: Partial<TurnDeliveryState['capabilities']> = {}): TurnDeliveryState {
  return { phase, capabilities: { ...baseCaps, ...caps }, ...overrides };
}

describe('CommandPolicy resolveDelivery phase x capability matrix', () => {
  const snapshotTable: Array<{ name: string; state: TurnDeliveryState; inputText: string }> = [];
  const phases: TurnPhase[] = ['idle', 'preparing', 'running', 'compacting', 'cancelling'];
  for (const phase of phases) {
    snapshotTable.push(
      { name: `${phase} native steer + queue`, state: makeState(phase, {}, { activeSteering: 'native' }), inputText: 'please continue' },
      { name: `${phase} extension steer + queue`, state: makeState(phase, {}, { activeSteering: 'extension_prompt' }), inputText: 'please continue' },
      { name: `${phase} rpc steer no queue`, state: makeState(phase, {}, { activeSteering: 'rpc', queuedFollowUp: false, queuedMessagesNative: false }), inputText: 'please continue' },
      { name: `${phase} no steer queue restart allowed`, state: makeState(phase, {}, { activeSteering: 'none', interrupt: 'immediate' }), inputText: 'please continue' },
      { name: `${phase} no steer no queue interrupt allowed`, state: makeState(phase, { allowInterruptRestart: true }, { activeSteering: 'none', queuedFollowUp: false, queuedMessagesNative: false, interrupt: 'cooperative' }), inputText: 'please continue' },
      { name: `${phase} no steer no queue interrupt forbidden`, state: makeState(phase, { allowInterruptRestart: false }, { activeSteering: 'none', queuedFollowUp: false, queuedMessagesNative: false, interrupt: 'none' }), inputText: 'please continue' },
    );
  }

  it('deterministic table snapshot over all 5 phases and capability combinations', () => {
    // Explicit compact expectation per phase group (keeps test self-contained without out-of-whitelist .snap files)
    for (const { name, state, inputText } of snapshotTable) {
      const d1 = resolveDelivery(state, { text: inputText });
      const d2 = resolveDelivery(state, { text: inputText });
      expect(d1, name).toEqual(d2);
      expect(typeof d1.reason).toBe('string');
      expect(d1.reason.length, name).toBeGreaterThan(0);
      if (state.phase === 'cancelling') expect(d1.kind, name).toBe('queue_after_active');
      if (state.phase === 'preparing' || state.phase === 'compacting') expect(d1.kind, name).toBe('queue_after_active');
      if (state.phase === 'idle') expect(d1.kind, name).toBe('start_immediately');
      if (state.phase === 'running') {
        if (state.capabilities.activeSteering !== 'none') expect(d1.kind, name).toBe('steer_active');
        else if (state.capabilities.queuedFollowUp || state.capabilities.queuedMessagesNative) expect(d1.kind, name).toBe('queue_after_active');
        else if (state.allowInterruptRestart === false || state.capabilities.interrupt === 'none') expect(d1.kind, name).toBe('queue_after_active');
        else expect(d1.kind, name).toBe('restart_active');
      }
    }
  });

  it('cancelling queues everything EXCEPT permission/elicitation replies', () => {
    const cancelling = makeState('cancelling', {}, { activeSteering: 'native' });
    const plain = resolveDelivery(cancelling, { text: 'new user message' });
    expect(plain.kind).toBe('queue_after_active');
    expect(plain.reason).toContain('cancelling');

    const slash = resolveDelivery(cancelling, { text: '/compact' });
    expect(slash.kind).toBe('queue_after_active');

    for (const inputKind of ['permission_reply', 'elicitation_reply'] as const) {
      const r = resolveDelivery(cancelling, { text: 'Approve', inputKind });
      expect(r.kind).toBe('start_immediately');
    }
  });

  it('slash and maintenance commands go to queue_after_active while running even with steering enabled', () => {
    const running = makeState('running', {}, { activeSteering: 'native' });
    for (const text of ['/clear', '/compact focus on auth', '/logout']) {
      const d = resolveDelivery(running, { text });
      expect(d.kind).toBe('queue_after_active');
    }
    expect(resolveDelivery(running, { text: ' /clear', isSlashCommand: true }).kind).toBe('queue_after_active');
    // Idle slash command starts immediately (new maintenance turn)
    expect(resolveDelivery(makeState('idle'), { text: '/compact' }).kind).toBe('start_immediately');
  });

  it('prioritizes active steer then queue then interrupt_restart and never mutates input state', () => {
    const deepFreeze = (o: unknown): void => {
      if (o && typeof o === 'object') {
        Object.freeze(o);
        for (const v of Object.values(o as Record<string, unknown>)) deepFreeze(v);
      }
    };
    const s1 = makeState('running', {}, { activeSteering: 'native' });
    deepFreeze(s1);
    expect(resolveDelivery(s1, { text: 'go' })).toEqual({ kind: 'steer_active', transport: 'native', reason: 'active_steer_supported_native' });

    const s2 = makeState('running', {}, { activeSteering: 'extension_prompt' });
    expect((resolveDelivery(s2, { text: 'go' }) as Extract<DeliveryDecision, { kind: 'steer_active' }>).transport).toBe('extension');

    const s3 = makeState('running', {}, { activeSteering: 'none', queuedFollowUp: true });
    expect(resolveDelivery(s3, { text: 'go' }).kind).toBe('queue_after_active');

    const s4 = makeState('running', {}, { activeSteering: 'none', queuedFollowUp: false, queuedMessagesNative: false, interrupt: 'immediate' });
    const r4 = resolveDelivery(s4, { text: 'go' });
    expect(r4).toEqual({ kind: 'restart_active', afterInterrupt: true, reason: 'steer_and_queue_unsupported_interrupt_restart_allowed' });
  });
});

describe('unattendedSteerAllowed strict background steering rules', () => {
  it('forbids steering during tool execution, pending requests, model mismatch, non-running or slash input', () => {
    const okState = makeState('running');
    expect(unattendedSteerAllowed(okState, { text: 'background status update' }).allowed).toBe(true);

    expect(unattendedSteerAllowed(makeState('running', { pendingToolInFlight: true }), { text: 'x' }).reason).toBe('unattended_never_interrupt_tool_in_flight');
    expect(unattendedSteerAllowed(makeState('running', { hasPendingRequest: true }), { text: 'x' }).reason).toBe('unattended_pending_request_blocks_steer');
    expect(unattendedSteerAllowed(makeState('running', { sameModelSelection: false }), { text: 'x' }).reason).toBe('unattended_requires_same_model_selection');
    expect(unattendedSteerAllowed(makeState('running', { queueHeldByHuman: true }), { text: 'x' }).allowed).toBe(false);
    expect(unattendedSteerAllowed(makeState('compacting'), { text: 'x' }).allowed).toBe(false);
    expect(unattendedSteerAllowed(okState, { text: '/clear' }).allowed).toBe(false);
    expect(unattendedSteerAllowed(makeState('running', {}, { activeSteering: 'none' }), { text: 'x' }).allowed).toBe(false);
  });
});

describe('decideForkPolicy native_fork vs portable_context', () => {
  it('returns native_fork only with nativeFork capability + same continuation + turn boundary', () => {
    expect(decideForkPolicy({ nativeFork: 'at_turn', sameContinuationIdentity: true, atTurnBoundary: true }).policy).toBe('native_fork');
    expect(decideForkPolicy({ nativeFork: 'whole', sameContinuationIdentity: true, atTurnBoundary: true }).policy).toBe('native_fork');
    expect(decideForkPolicy({ nativeFork: 'none', sameContinuationIdentity: true, atTurnBoundary: true }).policy).toBe('portable_context');
    expect(decideForkPolicy({ nativeFork: 'whole', sameContinuationIdentity: false, atTurnBoundary: true }).policy).toBe('portable_context');
    expect(decideForkPolicy({ nativeFork: 'at_turn', sameContinuationIdentity: true, atTurnBoundary: false }).reason).toBe('fork_requires_turn_boundary');
  });
});
