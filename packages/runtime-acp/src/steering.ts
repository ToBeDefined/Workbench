import type { PromptInput, SteerAck } from '@wb/contracts/agent';
import { promptInputText } from '@wb/contracts/agent';
import { AcpRuntimeError } from './errors.js';
import {
  registerAcpSessionExtension,
  toAcpPromptBlocks,
  type AcpSessionControlPort,
} from './session.js';

export function isSteeringAdvertised(initResponse: { _meta?: Record<string, unknown> | null } | null | undefined): boolean {
  const meta = initResponse?._meta;
  if (!meta || typeof meta !== 'object') return false;
  const st = (meta as Record<string, unknown>).steering;
  return Boolean(st && typeof st === 'object' && (st as Record<string, unknown>).supported === true);
}

/**
 * Sends _session/steering when initialize advertised _meta.steering.supported === true.
 * Maps outcomes: injected / startedNewTurn -> injected; promptRequired -> prompt_required (NEVER resends prompt text);
 * failed/unknown -> prompt_required with reason.
 */
export async function steerViaAcpExtension(input: PromptInput, signal: AbortSignal, ctrl: AcpSessionControlPort): Promise<SteerAck> {
  if (ctrl.capabilities.activeSteering !== 'extension_prompt') {
    return { kind: 'unsupported' };
  }
  if (signal?.aborted) {
    throw new AcpRuntimeError('Steer aborted before send', { domainCode: 'CANCELLED', reasonCode: 'steer_aborted' });
  }
  const text = promptInputText(input);
  const blocks = toAcpPromptBlocks(input, ctrl.capabilities);
  if (!text.trim() && blocks.length === 0) {
    return { kind: 'prompt_required', reason: 'empty_steer_input' };
  }

  try {
    const res = (await ctrl.request('_session/steering', {
      sessionId: ctrl.nativeSessionId,
      prompt: blocks,
      // queue is omp's actual field; idleBehavior:'promptRequired' carried per architecture contract (unknown keys ignored safely)
      _meta: { steering: { queue: 'steering', idleBehavior: 'promptRequired' } },
    })) as Record<string, unknown> | undefined;

    const outcome = typeof res?.outcome === 'string' ? res.outcome : '';
    if (outcome === 'injected' || outcome === 'startedNewTurn') {
      return { kind: 'injected' };
    }
    if (outcome === 'promptRequired') {
      // Hard rule: return prompt_required; never silently resend text as a new prompt.
      return { kind: 'prompt_required', reason: 'steering_prompt_required' };
    }
    return {
      kind: 'prompt_required',
      reason: typeof res?.reason === 'string' ? res.reason : `steering_outcome_${outcome || 'unknown'}`,
    };
  } catch {
    return { kind: 'prompt_required', reason: 'steering_delivery_failed_check_before_retry' };
  }
}

export function installAcpSteeringExtension(): void {
  registerAcpSessionExtension('steering', {
    steer: steerViaAcpExtension,
  });
}

installAcpSteeringExtension();
