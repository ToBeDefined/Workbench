import type { CiWatchPortInput, CiWatchPortResult } from '@wb/workflow/gitlab-ports';
import {
  CiPoller,
  type CiPollerOptions,
  type CiTickResult,
} from '@wb/forge-gitlab/ci-watch';
import { GitLabCiReader } from '@wb/forge-gitlab/ci-read';
import type { CiJobLike, CiPipelineLike } from '@wb/forge-gitlab/ci-normalize';
import type { ForgeReadTransport } from '@wb/forge-gitlab/mr-read';

export interface CiWatchPort {
  startCiWatch(input: CiWatchPortInput): Promise<CiWatchPortResult>;
}

export interface CiWatchPortDeps {
  project?: string | number | undefined;
  hostname?: string | undefined;
  transport?: ForgeReadTransport | undefined;
  ciReader?: Pick<GitLabCiReader, 'listPipelinesBySha' | 'listPipelineJobs'> | undefined;
  fetchPipeline?: ((expectedSha: string) => Promise<CiPipelineLike | null | undefined>) | undefined;
  fetchJobs?: ((pipelineId: number | string) => Promise<CiJobLike[]>) | undefined;
  createPoller?: ((opts: CiPollerOptions) => CiPoller) | undefined;
  timeoutMs?: number | undefined;
  runningIntervalMs?: number | undefined;
  queuedIntervalMs?: number | undefined;
  jitterRatio?: number | undefined;
  nowFn?: (() => number) | undefined;
  sleepFn?: ((ms: number, signal?: AbortSignal) => Promise<void>) | undefined;
  logDigester?: ((rawTail: string) => string | { summary?: string | undefined; text?: string | undefined }) | undefined;
  fetchTraceText?: ((jobId: number | string) => Promise<string>) | undefined;
}

export function sleepWithAbort(ms: number, signal?: AbortSignal | undefined): Promise<void> {
  return new Promise<void>((resolve) => {
    if (signal?.aborted || ms <= 0) {
      resolve();
      return;
    }
    let settled = false;
    const finish = (): void => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      signal?.removeEventListener('abort', onAbort);
      resolve();
    };
    const onAbort = (): void => finish();
    const timer = setTimeout(finish, ms);
    if (signal) signal.addEventListener('abort', onAbort, { once: true });
  });
}

function toNumberOrUndefined(v: number | string | undefined): number | undefined {
  if (typeof v === 'number' && Number.isFinite(v)) return v;
  if (typeof v === 'string' && /^\d+$/.test(v)) return Number(v);
  return undefined;
}

export function mapCiTickToWatchResult(tick: Extract<CiTickResult, { state: 'settled' }>): CiWatchPortResult {
  const pipelineId = toNumberOrUndefined(tick.pipelineId);
  const failedJobs = (tick.failedJobs ?? []).map((j) => ({
    id: toNumberOrUndefined(j.id) ?? 0,
    name: j.name,
    failureCategory: j.category,
  }));
  const summary = tick.traceSummary ? `${tick.summary}\nTrace summary:\n${tick.traceSummary}` : tick.summary;
  return {
    outcome: tick.outcome,
    ...(pipelineId !== undefined ? { pipelineId } : {}),
    ...(tick.pipelineSha !== undefined ? { pipelineSha: tick.pipelineSha } : {}),
    status: tick.status,
    failedJobIds: (tick.failedJobIds ?? []).map((id) => toNumberOrUndefined(id) ?? 0),
    failedJobs,
    summary,
  };
}

export class CiWatchPortAdapter implements CiWatchPort {
  constructor(private readonly deps: CiWatchPortDeps = {}) {}

  private resolveReader(): Pick<GitLabCiReader, 'listPipelinesBySha' | 'listPipelineJobs'> {
    if (this.deps.ciReader) return this.deps.ciReader;
    const reader = new GitLabCiReader({
      ...(this.deps.transport !== undefined ? { transport: this.deps.transport } : {}),
      ...(this.deps.hostname !== undefined ? { hostname: this.deps.hostname } : {}),
    });
    return reader;
  }

  async startCiWatch(input: CiWatchPortInput): Promise<CiWatchPortResult> {
    const expectedSha = input.expectedHeadSha || input.headSha;
    if (!expectedSha || typeof expectedSha !== 'string') {
      return { outcome: 'ci_timeout', summary: 'CI watch requires non-empty expectedHeadSha', failedJobIds: [], failedJobs: [] };
    }
    const project = input.project ?? this.deps.project;
    const timeoutMs = input.timeoutMs ?? this.deps.timeoutMs ?? 30 * 60_000;
    const signal = input.signal;

    const sleepImpl = async (ms: number): Promise<void> => {
      if (this.deps.sleepFn) await this.deps.sleepFn(ms, signal);
      else await sleepWithAbort(ms, signal);
    };

    const pollerOpts: CiPollerOptions = {
      expectedHeadSha: expectedSha,
      timeoutMs,
      ...(this.deps.runningIntervalMs !== undefined ? { runningIntervalMs: this.deps.runningIntervalMs } : {}),
      ...(this.deps.queuedIntervalMs !== undefined ? { queuedIntervalMs: this.deps.queuedIntervalMs } : {}),
      ...(this.deps.jitterRatio !== undefined ? { jitterRatio: this.deps.jitterRatio } : {}),
      ...(this.deps.nowFn !== undefined ? { nowFn: this.deps.nowFn } : {}),
      sleepFn: sleepImpl,
      ...(this.deps.logDigester !== undefined ? { logDigester: this.deps.logDigester } : {}),
      ...(this.deps.fetchTraceText !== undefined ? { fetchTraceText: this.deps.fetchTraceText } : {}),
    };

    if (this.deps.fetchPipeline) {
      pollerOpts.fetchPipeline = this.deps.fetchPipeline;
      if (this.deps.fetchJobs) pollerOpts.fetchJobs = this.deps.fetchJobs;
    } else {
      const reader = this.resolveReader();
      pollerOpts.listPipelinesBySha = (sha: string) => reader.listPipelinesBySha(project ?? '', sha, input.ref, { fresh: true });
      pollerOpts.listPipelineJobs = (pid: number | string) => reader.listPipelineJobs(project ?? '', pid);
    }

    const poller = this.deps.createPoller ? this.deps.createPoller(pollerOpts) : new CiPoller(pollerOpts);
    const startedAt = (this.deps.nowFn ?? Date.now)();

    for (let guard = 0; guard < 100_000; guard += 1) {
      if (signal?.aborted) {
        return { outcome: 'ci_timeout', summary: 'CI watch aborted by caller cancellation', status: 'aborted', failedJobIds: [], failedJobs: [] };
      }
      const now = (this.deps.nowFn ?? Date.now)();
      if (now - startedAt > timeoutMs + 5_000) {
        return { outcome: 'ci_timeout', summary: `CI watch exceeded timeoutMs=${timeoutMs} for head ${expectedSha}`, status: 'timeout', failedJobIds: [], failedJobs: [] };
      }
      const tick = await poller.tick();
      if (tick.state === 'settled') {
        return mapCiTickToWatchResult(tick);
      }
      if (tick.state === 'stale_sha') {
        // Non-terminal: a stale pipeline sha is never green; keep waiting for exact expectedHeadSha until timeout.
        await sleepImpl(tick.wakeAfterMs);
        continue;
      }
      await sleepImpl(tick.wakeAfterMs);
    }

    return { outcome: 'ci_timeout', summary: `CI watch exceeded tick guard for head ${expectedSha}`, status: 'tick_guard', failedJobIds: [], failedJobs: [] };
  }

  watch(input: CiWatchPortInput): Promise<CiWatchPortResult> {
    return this.startCiWatch(input);
  }
}

export function createCiWatchPort(deps: CiWatchPortDeps = {}): CiWatchPortAdapter {
  return new CiWatchPortAdapter(deps);
}
