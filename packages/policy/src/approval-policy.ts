import { z } from 'zod';
import type { PolicyDecision } from '@wb/contracts/policy';
import { ApprovalTimeoutPolicySchema } from './autonomy.js';
import type { ApprovalTimeoutPolicy } from './autonomy.js';

export { ApprovalTimeoutPolicySchema };
export type { ApprovalTimeoutPolicy };

export const PERMANENT_GRANT_OPTION_KINDS = new Set(['allow_always', 'allow_session', 'allow_persistent', 'allow_forever', 'reject_always']);

export interface PermissionOptionLike {
  optionId: string;
  kind?: string;
  name?: string;
  title?: string;
  [key: string]: unknown;
}

export function isPermanentOrAlwaysOption(option: PermissionOptionLike): boolean {
  if (option.kind && PERMANENT_GRANT_OPTION_KINDS.has(option.kind)) return true;
  const text = `${option.optionId} ${option.name ?? ''} ${option.title ?? ''}`.toLowerCase();
  return /allow[_\s-]*(always|session|forever|persistent)|always[_\s-]*allow|永久|始终允许/.test(text);
}

export function selectAllowOnceOptionId(options: readonly PermissionOptionLike[]): string | null {
  const safe = options.filter((o) => !isPermanentOrAlwaysOption(o));
  const exactKind = safe.find((o) => o.kind === 'allow_once');
  if (exactKind) return exactKind.optionId;
  const fallbackKind = safe.find((o) => o.kind === undefined && /^allow[_-]?once$/i.test(o.optionId));
  return fallbackKind ? fallbackKind.optionId : null;
}

export function selectRejectOnceOptionId(options: readonly PermissionOptionLike[]): string | null {
  const exact = options.find((o) => o.kind === 'reject_once' && !isPermanentOrAlwaysOption(o));
  if (exact) return exact.optionId;
  const safe = options.filter((o) => !isPermanentOrAlwaysOption(o) && /^reject[_-]?once$/i.test(o.optionId));
  return safe[0]?.optionId ?? null;
}

export interface AutoAnswerResult {
  optionId: string;
  kind: 'allow_once' | 'reject_once';
}

export function autoAnswerPermissionOptions(
  options: readonly PermissionOptionLike[],
  decisionOrAction: PolicyDecision | { decision: string } | { action: string }
): AutoAnswerResult | null {
  const d =
    'decision' in decisionOrAction && typeof decisionOrAction.decision === 'string'
      ? decisionOrAction.decision
      : 'action' in decisionOrAction && typeof decisionOrAction.action === 'string'
        ? decisionOrAction.action
        : '';
  if (d === 'allow' || d === 'allow_once') {
    const optionId = selectAllowOnceOptionId(options);
    return optionId ? { optionId, kind: 'allow_once' } : null;
  }
  if (d === 'deny') {
    const optionId = selectRejectOnceOptionId(options);
    return optionId ? { optionId, kind: 'reject_once' } : null;
  }
  return null;
}

export function defaultApprovalTimeoutPolicy(riskClass: ApprovalTimeoutPolicy['riskClass'] = 'medium'): ApprovalTimeoutPolicy {
  return ApprovalTimeoutPolicySchema.parse({ riskClass, timeoutAction: 'pause_safe', timeoutMs: 600_000 });
}

export function resolveTimeoutAction(policy: ApprovalTimeoutPolicy, riskClass: ApprovalTimeoutPolicy['riskClass']): 'pause_safe' | 'deny' | 'use_recommended' {
  if (policy.timeoutAction === 'use_recommended') {
    if (riskClass === 'low' && policy.riskClass === 'low' && policy.lowRiskPreferenceConfirmed === true) {
      return 'use_recommended';
    }
    return 'pause_safe';
  }
  return policy.timeoutAction;
}
