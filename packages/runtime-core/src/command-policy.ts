import type {
  DeliveryDecision,
  DeliveryInput,
  ForkPolicyDecision,
  ForkPolicyInput,
  SteerTransport,
  TurnDeliveryState,
  UnattendedSteerVerdict,
} from './policy-types.js';

export type {
  DeliveryDecision,
  DeliveryInput,
  TurnDeliveryState,
  TurnPhase,
  SteerTransport,
  CommandPolicyCapabilities,
  UnattendedSteerVerdict,
  ForkPolicyDecision,
  ForkPolicyInput,
  ForkExecutionPolicy,
} from './policy-types.js';
export { TurnPhaseSchema } from './policy-types.js';

const MAINTENANCE_SLASH_PREFIXES = ['/compact', '/logout', '/clear'];

export function isSlashCommandText(text: string): boolean {
  return /^\s*\//.test(text);
}

export function isMaintenanceCommandText(text: string): boolean {
  const t = text.trim().toLowerCase();
  return MAINTENANCE_SLASH_PREFIXES.some((p) => t === p || t.startsWith(`${p} `) || t.startsWith(`${p}\n`));
}

function steerTransportOf(state: TurnDeliveryState): SteerTransport | null {
  const a = state.capabilities.activeSteering;
  if (a === 'native') return 'native';
  if (a === 'extension_prompt') return 'extension';
  if (a === 'rpc') return 'rpc';
  return null;
}

function queueSupported(state: TurnDeliveryState): boolean {
  const c = state.capabilities;
  return c.queuedFollowUp === true || c.queuedMessagesNative === true;
}

function interruptRestartAllowed(state: TurnDeliveryState): boolean {
  if (state.capabilities.interrupt === 'none') return false;
  return state.allowInterruptRestart !== false;
}

/**
 * Pure, side-effect-free delivery arbitration shared by all AgentDrivers and the ACP Facade.
 * Priority: immediate replies / idle -> queue guards (phase/slash/human hold/model mismatch)
 * -> active steer -> queue -> interrupt_restart -> safe queue fallback.
 */
export function resolveDelivery(state: TurnDeliveryState, input: DeliveryInput): DeliveryDecision {
  const inputKind = input.inputKind ?? 'user_text';

  if (inputKind === 'permission_reply' || inputKind === 'elicitation_reply') {
    return { kind: 'start_immediately', reason: 'pending_permission_or_elicitation_reply_allowed' };
  }

  if (state.phase === 'cancelling') {
    return { kind: 'queue_after_active', reason: 'phase_cancelling_queues_non_reply_input' };
  }

  const isSlash = input.isSlashCommand ?? isSlashCommandText(input.text);
  const isMaint = input.isMaintenanceCommand ?? (inputKind === 'maintenance' || isMaintenanceCommandText(input.text));

  if (state.phase === 'preparing' || state.phase === 'compacting') {
    return { kind: 'queue_after_active', reason: `phase_${state.phase}_no_direct_steer` };
  }

  if (isSlash || isMaint) {
    if (state.phase === 'idle') {
      return { kind: 'start_immediately', reason: 'idle_slash_or_maintenance_starts_directly' };
    }
    return { kind: 'queue_after_active', reason: isMaint ? 'maintenance_command_queued_not_steered' : 'slash_command_queued_not_steered' };
  }

  if (state.phase === 'idle') {
    return { kind: 'start_immediately', reason: 'session_idle_start_immediately' };
  }

  // Remaining phase: running
  if (state.queueHeldByHuman) {
    return { kind: 'queue_after_active', reason: 'queue_held_by_human' };
  }
  if (state.sameModelSelection === false) {
    return { kind: 'queue_after_active', reason: 'model_selection_mismatch_no_steer' };
  }

  const transport = steerTransportOf(state);
  if (transport) {
    return { kind: 'steer_active', transport, reason: `active_steer_supported_${transport}` };
  }

  if (queueSupported(state)) {
    return { kind: 'queue_after_active', reason: 'steer_unsupported_fallback_queue' };
  }

  if (interruptRestartAllowed(state)) {
    return { kind: 'restart_active', afterInterrupt: true, reason: 'steer_and_queue_unsupported_interrupt_restart_allowed' };
  }

  return { kind: 'queue_after_active', reason: 'interrupt_restart_not_allowed_safe_queue' };
}

/**
 * Strict gate for background/watcher automatic steering:
 * never interrupt an in-flight tool, never steer while a permission/elicitation request is pending,
 * require same model selection, active steering capability and running non-held queue.
 */
export function unattendedSteerAllowed(state: TurnDeliveryState, input: DeliveryInput): UnattendedSteerVerdict {
  if (state.phase !== 'running') return { allowed: false, reason: `unattended_requires_running_phase_${state.phase}` };
  if (!steerTransportOf(state)) return { allowed: false, reason: 'unattended_active_steering_unsupported' };
  if (state.pendingToolInFlight) return { allowed: false, reason: 'unattended_never_interrupt_tool_in_flight' };
  if (state.hasPendingRequest) return { allowed: false, reason: 'unattended_pending_request_blocks_steer' };
  if (state.sameModelSelection === false) return { allowed: false, reason: 'unattended_requires_same_model_selection' };
  if (state.queueHeldByHuman) return { allowed: false, reason: 'unattended_queue_held_by_human' };
  const inputKind = input.inputKind ?? 'user_text';
  if (inputKind !== 'user_text' || input.isSlashCommand || isSlashCommandText(input.text) || input.isMaintenanceCommand || isMaintenanceCommandText(input.text)) {
    return { allowed: false, reason: 'unattended_non_plain_user_text_forbidden' };
  }
  return { allowed: true, reason: 'unattended_steer_constraints_satisfied' };
}

export function decideForkPolicy(input: ForkPolicyInput): ForkPolicyDecision {
  if (input.nativeFork === 'none') {
    return { policy: 'portable_context', reason: 'native_fork_not_supported_by_driver' };
  }
  if (!input.sameContinuationIdentity) {
    return { policy: 'portable_context', reason: 'fork_requires_same_continuation_identity' };
  }
  if (!input.atTurnBoundary) {
    return { policy: 'portable_context', reason: 'fork_requires_turn_boundary' };
  }
  return { policy: 'native_fork', reason: input.nativeFork === 'at_turn' ? 'native_at_turn_fork_eligible' : 'native_whole_fork_eligible_at_turn_boundary' };
}
