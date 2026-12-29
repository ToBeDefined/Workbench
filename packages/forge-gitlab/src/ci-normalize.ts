import type { CiStatusNormalization, NormalizedCiStatus } from '@wb/contracts/forge';

export interface CiNormalizeOptions {
  allowFailure?: boolean | undefined;
  kind?: 'job' | 'pipeline' | string | undefined;
  required?: boolean | undefined;
  stuck?: boolean | undefined;
  runnerAssigned?: boolean | undefined;
  failureReason?: string | undefined;
}

const INFRA_REASONS = new Set([
  'runner_system_failure',
  'stuck_or_timeout_failure',
  'scheduler_failure',
  'runner_unavailable',
  'server_timeout',
  'job_execution_timeout_runner',
]);

export function isInfraFailureReason(reason: string | undefined): boolean {
  if (!reason) return false;
  if (INFRA_REASONS.has(reason)) return true;
  return /runner.*(unassigned|not available|unavailable|stuck)|stuck.*runner/i.test(reason);
}

export function normalizeCiStatus(rawStatus: string, opts: CiNormalizeOptions = {}): CiStatusNormalization {
  const status = String(rawStatus ?? '').trim().toLowerCase();
  const allowFailure = opts.allowFailure === true;

  if (opts.stuck === true || status === 'infra_waiting' || status === 'stuck' || status === 'runner_unassigned') {
    return { normalized: 'infra_waiting', blocking: true };
  }
  if (status === 'pending' && opts.runnerAssigned === false) {
    return { normalized: 'infra_waiting', blocking: true };
  }
  if (status === 'failed' && isInfraFailureReason(opts.failureReason) && !allowFailure) {
    return { normalized: 'failed', blocking: true };
  }

  switch (status) {
    case 'success':
    case 'passed':
      return { normalized: 'passed', blocking: false };
    case 'failed':
      return { normalized: 'failed', blocking: !allowFailure };
    case 'canceled':
    case 'cancelled':
      return { normalized: 'canceled', blocking: !allowFailure };
    case 'skipped':
      return { normalized: 'skipped', blocking: false };
    case 'manual':
      return { normalized: 'manual_blocked', blocking: Boolean(opts.required) };
    case 'created':
    case 'pending':
    case 'scheduled':
      return { normalized: 'queued', blocking: true };
    case 'running':
    case 'preparing':
      return { normalized: 'running', blocking: true };
    case 'waiting_for_resource':
      return { normalized: 'infra_waiting', blocking: true };
    default:
      return { normalized: 'running', blocking: true };
  }
}

export interface CiStatusDetail extends CiStatusNormalization {
  rawStatus: string;
}

export function describeCiStatus(rawStatus: string, opts: CiNormalizeOptions = {}): CiStatusDetail {
  const norm = normalizeCiStatus(rawStatus, opts);
  return { ...norm, rawStatus: String(rawStatus ?? '') };
}

export function isTerminalCiStatus(normalized: NormalizedCiStatus): boolean {
  return normalized === 'passed' || normalized === 'failed' || normalized === 'canceled' || normalized === 'skipped';
}

export interface CiJobLike {
  id: number | string;
  name: string;
  status: string;
  allowFailure?: boolean | undefined;
  allow_failure?: boolean | undefined;
  failureReason?: string | undefined;
  failure_reason?: string | undefined;
  runner?: Record<string, unknown> | null | undefined;
  normalized?: NormalizedCiStatus | undefined;
  blocking?: boolean | undefined;
  webUrl?: string | undefined;
  web_url?: string | undefined;
}

export interface CiPipelineLike {
  id?: number | string | undefined;
  sha: string;
  status: string;
  ref?: string | undefined;
  webUrl?: string | undefined;
  web_url?: string | undefined;
  jobs?: CiJobLike[] | undefined;
}

export function jobAllowFailure(job: CiJobLike): boolean {
  return Boolean(job.allowFailure ?? job.allow_failure ?? false);
}

export function jobFailureReason(job: CiJobLike): string | undefined {
  return job.failureReason ?? job.failure_reason;
}

export function normalizeCiJob(job: CiJobLike, opts: { required?: boolean | undefined } = {}) {
  const allowFailure = jobAllowFailure(job);
  const stuck = job.status.toLowerCase() === 'pending' && job.runner !== undefined && job.runner === null && (job as { stuck?: boolean }).stuck === true;
  const norm = normalizeCiStatus(job.status, {
    allowFailure,
    kind: 'job',
    ...(opts.required !== undefined ? { required: opts.required } : {}),
    ...(stuck ? { stuck: true } : {}),
    ...(jobFailureReason(job) !== undefined ? { failureReason: jobFailureReason(job) } : {}),
  });
  return {
    id: job.id,
    name: job.name,
    rawStatus: job.status,
    status: job.status,
    normalized: norm.normalized,
    blocking: norm.blocking,
    allowFailure,
    failureReason: jobFailureReason(job),
  };
}
