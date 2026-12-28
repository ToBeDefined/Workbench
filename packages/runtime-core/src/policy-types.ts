import { z } from 'zod';
import type { AgentCapabilities } from '@wb/contracts/capabilities';

export const TurnPhaseSchema = z.enum(['idle', 'preparing', 'running', 'compacting', 'cancelling']);
export type TurnPhase = z.infer<typeof TurnPhaseSchema>;

export type SteerTransport = 'native' | 'extension' | 'rpc';

/** Subset of AgentCapabilities used by delivery arbitration; `activeSteering` also allows 'rpc' for RPC-native steer. */
export type CommandPolicyCapabilities = Omit<Partial<AgentCapabilities>, 'activeSteering' | 'interrupt'> & {
  activeSteering: AgentCapabilities['activeSteering'] | 'rpc';
  interrupt: AgentCapabilities['interrupt'] | 'none';
};

export type InputKind = 'user_text' | 'permission_reply' | 'elicitation_reply' | 'maintenance';

export interface DeliveryInput {
  text: string;
  inputKind?: InputKind;
  isSlashCommand?: boolean;
  isMaintenanceCommand?: boolean;
}

export interface TurnDeliveryState {
  phase: TurnPhase;
  capabilities: CommandPolicyCapabilities;
  hasPendingRequest?: boolean;
  pendingToolInFlight?: boolean;
  sameModelSelection?: boolean;
  queueHeldByHuman?: boolean;
  allowInterruptRestart?: boolean;
}

export type DeliveryDecision =
  | { kind: 'start_immediately'; reason: string }
  | { kind: 'steer_active'; transport: SteerTransport; reason: string }
  | { kind: 'queue_after_active'; reason: string }
  | { kind: 'restart_active'; afterInterrupt: true; reason: string };

export interface UnattendedSteerVerdict {
  allowed: boolean;
  reason: string;
}

export type ForkExecutionPolicy = 'native_fork' | 'portable_context';

export interface ForkPolicyInput {
  nativeFork: AgentCapabilities['nativeFork'];
  sameContinuationIdentity: boolean;
  atTurnBoundary: boolean;
}

export interface ForkPolicyDecision {
  policy: ForkExecutionPolicy;
  reason: string;
}
