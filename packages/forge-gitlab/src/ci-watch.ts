import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFile } from 'node:child_process';
import { buildProjectEndpoint } from './fields.js';
import { redactTokenText } from './secure-fetch.js';
import {
  isInfraFailureReason,
  jobAllowFailure,
  jobFailureReason,
  normalizeCiStatus,
  type CiJobLike,
  type CiPipelineLike,
} from './ci-normalize.js';

export type CiOutcomeKind = 'ci_green' | 'ci_code_fail' | 'ci_infra_fail' | 'ci_timeout';

export interface PipelineGateInput {
  pipeline: CiPipelineLike;
  jobs?: CiJobLike[] | undefined;
  expectedHeadSha: string;
  requiredJobNames?: string[] | undefined;
}

export interface JobFailureItem {
  id: number | string;
  name: string;
  status: string;
  failureReason?: string | undefined;
  category: 'code' | 'infra';
}

export interface JobRefItem {
  id: number | string;
  name: string;
  status: string;
}

export interface PipelineGateVerdict {
  decision: 'pass' | 'fail' | 'pending' | 'stale_sha';
  outcome: CiOutcomeKind | 'ci_pending' | 'ci_stale_sha';
  pass: boolean;
  ok: boolean;
  blocking: boolean;
  staleSha: boolean;
  expectedHeadSha: string;
  pipelineSha: string;
  pipelineId?: number | string | undefined;
  pipelineStatus: string;
  failedJobs: JobFailureItem[];
  failedJobIds: Array<number | string>;
  infraFailedJobIds: Array<number | string>;
  nonBlockingFailures: JobRefItem[];
  unexecutedManualJobs: JobRefItem[];
  unexecutedManualJobNames: string[];
  requiredManualPendingJobs: JobRefItem[];
  missingRequiredJobs: string[];
  activeJobs: JobRefItem[];
  summary: string;
}

export function evaluatePipelineGate(input: PipelineGateInput): PipelineGateVerdict {
  const { pipeline, expectedHeadSha } = input;
  const jobs = input.jobs ?? pipeline.jobs ?? [];
  const requiredSet = input.requiredJobNames ? new Set(input.requiredJobNames) : undefined;

  const failedJobs: JobFailureItem[] = [];
  const nonBlockingFailures: JobRefItem[] = [];
  const unexecutedManualJobs: JobRefItem[] = [];
  const requiredManualPendingJobs: JobRefItem[] = [];
  const activeJobs: JobRefItem[] = [];
  const presentNames = new Set<string>();
  const blockingJobIds = new Set<number | string>();

  const baseOut: PipelineGateVerdict = {
    decision: 'pending',
    outcome: 'ci_pending',
    pass: false,
    ok: false,
    blocking: true,
    staleSha: false,
    expectedHeadSha,
    pipelineSha: pipeline.sha,
    ...(pipeline.id !== undefined ? { pipelineId: pipeline.id } : {}),
    pipelineStatus: pipeline.status,
    failedJobs,
    failedJobIds: [],
    infraFailedJobIds: [],
    nonBlockingFailures,
    unexecutedManualJobs,
    unexecutedManualJobNames: [],
    requiredManualPendingJobs,
    missingRequiredJobs: [],
    activeJobs,
    summary: '',
  };

  if (pipeline.sha !== expectedHeadSha) {
    return {
      ...baseOut,
      decision: 'stale_sha',
      outcome: 'ci_stale_sha',
      staleSha: true,
      summary: `Pipeline ${String(pipeline.id ?? '?')} is for sha ${pipeline.sha}, expected ${expectedHeadSha}; refusing to evaluate stale pipeline`,
    };
  }

  for (const job of jobs) {
    presentNames.add(job.name);
    const raw = job.status.toLowerCase();
    const allowFailure = jobAllowFailure(job);
    const isManual = raw === 'manual';
    const isRequired = requiredSet ? requiredSet.has(job.name) : !isManual;

    if (isManual) {
      const ref = { id: job.id, name: job.name, status: job.status };
      if (isRequired) {
        requiredManualPendingJobs.push(ref);
        blockingJobIds.add(job.id);
      } else {
        unexecutedManualJobs.push(ref);
      }
      continue;
    }

    if (raw === 'failed' || raw === 'canceled' || raw === 'cancelled') {
      if (allowFailure || (!isRequired && requiredSet !== undefined)) {
        nonBlockingFailures.push({ id: job.id, name: job.name, status: job.status });
        continue;
      }
      const reason = jobFailureReason(job);
      const category: 'code' | 'infra' = raw === 'failed' && isInfraFailureReason(reason) ? 'infra' : 'code';
      failedJobs.push({
        id: job.id,
        name: job.name,
        status: job.status,
        ...(reason !== undefined ? { failureReason: reason } : {}),
        category,
      });
      blockingJobIds.add(job.id);
      continue;
    }

    const norm = normalizeCiStatus(job.status, {
      allowFailure,
      kind: 'job',
      required: isRequired,
      ...(job.runner !== undefined ? { runnerAssigned: job.runner !== null } : {}),
    });
    if (norm.normalized === 'queued' || norm.normalized === 'running' || norm.normalized === 'infra_waiting') {
      if (isRequired || raw === 'running' || raw === 'preparing') {
        activeJobs.push({ id: job.id, name: job.name, status: job.status });
        if (isRequired) blockingJobIds.add(job.id);
      }
    }
  }

  const missingRequiredJobs: string[] = [];
  if (requiredSet) {
    for (const name of requiredSet) {
      if (!presentNames.has(name)) missingRequiredJobs.push(name);
    }
  }
  baseOut.missingRequiredJobs = missingRequiredJobs;
  baseOut.failedJobIds = failedJobs.map((j) => j.id);
  baseOut.infraFailedJobIds = failedJobs.filter((j) => j.category === 'infra').map((j) => j.id);
  baseOut.unexecutedManualJobNames = unexecutedManualJobs.map((j) => j.name);

  const codeFailures = failedJobs.filter((j) => j.category === 'code');
  const infraFailures = failedJobs.filter((j) => j.category === 'infra');

  if (codeFailures.length > 0) {
    baseOut.decision = 'fail';
    baseOut.outcome = 'ci_code_fail';
    baseOut.summary = `CI code failure on ${expectedHeadSha}: ${codeFailures.map((j) => j.name).join(', ')} failed`;
    return baseOut;
  }
  if (infraFailures.length > 0) {
    baseOut.decision = 'fail';
    baseOut.outcome = 'ci_infra_fail';
    baseOut.summary = `CI infra failure on ${expectedHeadSha}: ${infraFailures.map((j) => j.name).join(', ')} failed (runner/infra)`;
    return baseOut;
  }

  const pipelineStatus = pipeline.status.toLowerCase();
  const pipelineStillRunning = jobs.length === 0
    ? pipelineStatus !== 'success' && pipelineStatus !== 'skipped'
    : pipelineStatus === 'running' || pipelineStatus === 'pending' || pipelineStatus === 'created';

  if (activeJobs.length > 0 || requiredManualPendingJobs.length > 0 || missingRequiredJobs.length > 0 || pipelineStillRunning) {
    const parts: string[] = [];
    if (activeJobs.length > 0) parts.push(`${activeJobs.length} job(s) active/queued (${activeJobs.slice(0, 5).map((j) => j.name).join(', ')})`);
    if (requiredManualPendingJobs.length > 0) parts.push(`required manual jobs pending: ${requiredManualPendingJobs.map((j) => j.name).join(', ')}`);
    if (missingRequiredJobs.length > 0) parts.push(`required jobs not yet created: ${missingRequiredJobs.join(', ')}`);
    if (jobs.length === 0) parts.push(`pipeline status ${pipeline.status}`);
    baseOut.summary = `CI not green yet on ${expectedHeadSha}: ${parts.join('; ')}`;
    return baseOut;
  }

  baseOut.decision = 'pass';
  baseOut.outcome = 'ci_green';
  baseOut.pass = true;
  baseOut.ok = true;
  baseOut.blocking = false;
  const notes: string[] = [];
  if (nonBlockingFailures.length > 0) notes.push(`${nonBlockingFailures.length} non-blocking (allow_failure) failure(s)`);
  if (unexecutedManualJobs.length > 0) notes.push(`${unexecutedManualJobs.length} optional manual job(s) unexecuted`);
  baseOut.summary = `CI passed for head ${expectedHeadSha}${notes.length > 0 ? ` (${notes.join('; ')})` : ''}`;
  return baseOut;
}

export interface TraceTailOptions {
  traceText?: string | undefined;
  traceFilePath?: string | undefined;
  maxRawBytes?: number | undefined;
  summaryMaxBytes?: number | undefined;
  digester?: ((rawTail: string) => string | { summary?: string | undefined; text?: string | undefined }) | undefined;
}

export interface TraceTailResult {
  rawTail: string;
  summary: string;
  totalBytes: number;
  truncated: boolean;
}

export function readFileTailSync(filePath: string, maxBytes: number): { text: string; totalBytes: number; truncated: boolean } {
  const fd = fs.openSync(filePath, 'r');
  try {
    const st = fs.fstatSync(fd);
    const totalBytes = st.size;
    const start = Math.max(0, totalBytes - maxBytes);
    const length = totalBytes - start;
    const buf = Buffer.alloc(length);
    if (length > 0) fs.readSync(fd, buf, 0, length, start);
    let slice = buf;
    if (start > 0) {
      let off = 0;
      while (off < slice.length && (slice[off] & 0xc0) === 0x80) off += 1;
      slice = slice.subarray(off);
    }
    return { text: slice.toString('utf8'), totalBytes, truncated: start > 0 };
  } finally {
    fs.closeSync(fd);
  }
}

export function summarizeTraceTail(rawTail: string, maxSummaryBytes = 4096): string {
  const lines = rawTail.split(/\r?\n/);
  const interesting = lines.filter((l) => /error|fail(?:ed|ure)?|exception|fatal|traceback|panic|✖|✗|assert/i.test(l) && l.trim().length > 0);
  const tailLines = lines.filter((l) => l.trim().length > 0).slice(-20);
  const picked = interesting.length > 0 ? [...interesting.slice(-40), '--- tail ---', ...tailLines] : tailLines;
  const joined = picked.join('\n');
  const buf = Buffer.from(joined, 'utf8');
  if (buf.length <= maxSummaryBytes) return joined;
  let end = maxSummaryBytes;
  while (end > 0 && (buf[end] & 0xc0) === 0x80) end -= 1;
  return buf.subarray(0, end).toString('utf8');
}

export function extractTraceTail(options: TraceTailOptions): TraceTailResult {
  const maxRawBytes = options.maxRawBytes ?? 64 * 1024;
  const summaryMax = Math.min(options.summaryMaxBytes ?? 4096, 4096);
  let text: string;
  let totalBytes: number;
  let truncated: boolean;
  if (options.traceFilePath) {
    const r = readFileTailSync(options.traceFilePath, maxRawBytes);
    text = r.text;
    totalBytes = r.totalBytes;
    truncated = r.truncated;
  } else {
    const raw = options.traceText ?? '';
    const buf = Buffer.from(raw, 'utf8');
    totalBytes = buf.length;
    let start = Math.max(0, totalBytes - maxRawBytes);
    while (start < totalBytes && (buf[start] & 0xc0) === 0x80) start += 1;
    text = buf.subarray(start).toString('utf8');
    truncated = start > 0;
  }

  let summary: string;
  if (options.digester) {
    const out = options.digester(text);
    summary = typeof out === 'string' ? out : (out.summary ?? out.text ?? summarizeTraceTail(text, summaryMax));
    const b = Buffer.from(summary, 'utf8');
    if (b.length > summaryMax) summary = b.subarray(0, summaryMax).toString('utf8');
  } else {
    summary = summarizeTraceTail(text, summaryMax);
  }

  return { rawTail: text, summary, totalBytes, truncated };
}

export async function downloadJobTraceTail(
  input: {
    project: string | number;
    jobId: number | string;
    maxRawBytes?: number | undefined;
    summaryMaxBytes?: number | undefined;
    digester?: ((rawTail: string) => string | { summary?: string | undefined; text?: string | undefined }) | undefined;
    glabBin?: string | undefined;
    hostname?: string | undefined;
    execImpl?: ((args: string[], destFile: string) => Promise<void>) | undefined;
  },
): Promise<TraceTailResult> {
  const realTmp = fs.realpathSync(os.tmpdir());
  const tmpDir = fs.mkdtempSync(path.join(realTmp, 'wb-ci-trace-'));
  try {
    const destFile = path.join(tmpDir, 'trace.log');
    if (input.execImpl) {
      await input.execImpl(['api', buildProjectEndpoint(input.project, `jobs/${input.jobId}/trace`)], destFile);
    } else {
      await new Promise<void>((resolve, reject) => {
        const args = ['api', buildProjectEndpoint(input.project, `jobs/${input.jobId}/trace`), ...(input.hostname ? ['--hostname', input.hostname] : [])];
        execFile(input.glabBin ?? 'glab', args, {
          encoding: 'utf8',
          maxBuffer: 128 * 1024 * 1024,
          timeout: 60_000,
          env: { ...process.env, GIT_TERMINAL_PROMPT: '0' },
        }, (error, stdout, stderr) => {
          if (error) {
            reject(new Error(`glab trace failed: ${redactTokenText(stderr || error.message, [])}`));
            return;
          }
          fs.writeFileSync(destFile, stdout);
          resolve();
        });
      });
      if (!fs.existsSync(destFile)) fs.writeFileSync(destFile, '');
    }
    return extractTraceTail({
      traceFilePath: destFile,
      maxRawBytes: input.maxRawBytes,
      summaryMaxBytes: input.summaryMaxBytes,
      digester: input.digester,
    });
  } finally {
    const realDir = fs.realpathSync(tmpDir);
    if (path.dirname(realDir) === realTmp && path.basename(realDir).startsWith('wb-ci-trace-')) {
      fs.rmSync(realDir, { recursive: true, force: true });
    }
  }
}

export class FakeClock {
  private currentMs: number;
  readonly sleeps: number[] = [];

  constructor(startMs = 1_700_000_000_000) {
    this.currentMs = startMs;
  }

  now(): number {
    return this.currentMs;
  }

  advance(ms: number): void {
    this.currentMs += ms;
  }

  sleep = async (ms: number): Promise<void> => {
    this.sleeps.push(ms);
    this.currentMs += ms;
  };
}

export interface CiPollerOptions {
  expectedHeadSha?: string | undefined;
  headSha?: string | undefined;
  project?: string | number | undefined;
  ref?: string | undefined;
  requiredJobNames?: string[] | undefined;
  timeoutMs?: number | undefined;
  runningIntervalMs?: number | undefined;
  queuedIntervalMs?: number | undefined;
  maxBackoffMs?: number | undefined;
  jitterRatio?: number | undefined;
  randomFn?: (() => number) | undefined;
  nowFn?: (() => number) | undefined;
  sleepFn?: ((ms: number) => Promise<void>) | undefined;
  fetchPipeline?: ((expectedSha: string) => Promise<CiPipelineLike | null | undefined>) | undefined;
  fetchJobs?: ((pipelineId: number | string) => Promise<CiJobLike[]>) | undefined;
  listPipelinesBySha?: ((sha: string) => Promise<CiPipelineLike[]>) | undefined;
  listPipelineJobs?: ((pipelineId: number | string) => Promise<CiJobLike[]>) | undefined;
  logDigester?: ((rawTail: string) => string | { summary?: string | undefined; text?: string | undefined }) | undefined;
  fetchTraceText?: ((jobId: number | string) => Promise<string>) | undefined;
}

export interface CiTickWaiting {
  state: 'waiting';
  wakeAfterMs: number;
  consecutiveErrors: number;
  reason: 'running' | 'queued' | 'infra_waiting' | 'retrying_error' | 'no_pipeline' | 'stale_sha' | 'manual_required';
  summary: string;
  error?: string | undefined;
}

export interface CiTickStaleSha {
  state: 'stale_sha';
  wakeAfterMs: number;
  expectedHeadSha: string;
  observedSha: string;
  summary: string;
}

export interface CiTickSettled {
  state: 'settled';
  verdict: CiOutcomeKind;
  outcome: CiOutcomeKind;
  summary: string;
  failedJobIds: Array<number | string>;
  failedJobs: JobFailureItem[];
  nonBlockingFailures: JobRefItem[];
  unexecutedManualJobs: JobRefItem[];
  pipelineId?: number | string | undefined;
  pipelineSha?: string | undefined;
  status: string;
  traceSummary?: string | undefined;
}

export type CiTickResult = CiTickWaiting | CiTickStaleSha | CiTickSettled;

export class CiPoller {
  readonly expectedHeadSha: string;
  private readonly opts: CiPollerOptions;
  private startedAtMs: number | undefined;
  private consecutiveErrors = 0;
  private lastVerdict: PipelineGateVerdict | undefined;

  constructor(opts: CiPollerOptions) {
    const sha = opts.expectedHeadSha ?? opts.headSha;
    if (!sha) throw new Error('CiPoller requires expectedHeadSha');
    this.expectedHeadSha = sha;
    this.opts = opts;
  }

  get pollAttempts(): number {
    return this.attemptCount;
  }

  private attemptCount = 0;

  private now(): number {
    return (this.opts.nowFn ?? Date.now)();
  }

  private computeIntervalMs(kind: 'running' | 'queued', errorCount: number): number {
    const base = kind === 'running'
      ? (this.opts.runningIntervalMs ?? 20_000)
      : (this.opts.queuedIntervalMs ?? 30_000);
    const maxBackoff = this.opts.maxBackoffMs ?? 300_000;
    const backoff = errorCount > 0 ? Math.min(maxBackoff, base * Math.pow(2, errorCount)) : Math.min(maxBackoff, base);
    const jitterRatio = this.opts.jitterRatio ?? 0;
    if (jitterRatio <= 0) return Math.max(1, Math.round(backoff));
    const rnd = this.opts.randomFn ? this.opts.randomFn() : Math.random();
    const factor = 1 + (rnd * 2 - 1) * jitterRatio;
    return Math.max(1, Math.round(backoff * factor));
  }

  private async loadPipeline(): Promise<CiPipelineLike | null | undefined> {
    if (this.opts.fetchPipeline) return this.opts.fetchPipeline(this.expectedHeadSha);
    if (this.opts.listPipelinesBySha) {
      const list = await this.opts.listPipelinesBySha(this.expectedHeadSha);
      const exact = list.filter((p) => p.sha === this.expectedHeadSha).sort((a, b) => Number(b.id ?? 0) - Number(a.id ?? 0));
      return exact[0] ?? null;
    }
    throw new Error('CiPoller requires fetchPipeline or listPipelinesBySha');
  }

  private async loadJobs(pipeline: CiPipelineLike): Promise<CiJobLike[]> {
    if (pipeline.jobs) return pipeline.jobs;
    const fn = this.opts.fetchJobs ?? this.opts.listPipelineJobs;
    if (!fn || pipeline.id === undefined) return [];
    return fn(pipeline.id);
  }

  async tick(): Promise<CiTickResult> {
    const now = this.now();
    if (this.startedAtMs === undefined) this.startedAtMs = now;
    this.attemptCount += 1;

    if (this.opts.timeoutMs !== undefined && now - this.startedAtMs >= this.opts.timeoutMs) {
      return {
        state: 'settled',
        verdict: 'ci_timeout',
        outcome: 'ci_timeout',
        summary: `CI watch timed out after ${now - this.startedAtMs}ms waiting for head ${this.expectedHeadSha}`,
        failedJobIds: this.lastVerdict?.failedJobIds ?? [],
        failedJobs: this.lastVerdict?.failedJobs ?? [],
        nonBlockingFailures: this.lastVerdict?.nonBlockingFailures ?? [],
        unexecutedManualJobs: this.lastVerdict?.unexecutedManualJobs ?? [],
        pipelineSha: this.expectedHeadSha,
        status: 'timeout',
      };
    }

    let pipeline: CiPipelineLike | null | undefined;
    try {
      pipeline = await this.loadPipeline();
    } catch (err) {
      return this.handleTransientError(err);
    }

    if (!pipeline) {
      return {
        state: 'waiting',
        wakeAfterMs: this.computeIntervalMs('queued', 0),
        consecutiveErrors: 0,
        reason: 'no_pipeline',
        summary: `No pipeline found yet for exact head ${this.expectedHeadSha}; continuing to poll`,
      };
    }

    if (pipeline.sha !== this.expectedHeadSha) {
      return {
        state: 'stale_sha',
        wakeAfterMs: this.computeIntervalMs('queued', 0),
        expectedHeadSha: this.expectedHeadSha,
        observedSha: pipeline.sha,
        summary: `Observed pipeline sha ${pipeline.sha} != expected head ${this.expectedHeadSha} (e.g. lagging MR head_pipeline cache); never treating as pass`,
      };
    }

    let jobs: CiJobLike[];
    try {
      jobs = await this.loadJobs(pipeline);
    } catch (err) {
      return this.handleTransientError(err);
    }

    this.consecutiveErrors = 0;
    const verdict = evaluatePipelineGate({
      pipeline,
      jobs,
      expectedHeadSha: this.expectedHeadSha,
      ...(this.opts.requiredJobNames !== undefined ? { requiredJobNames: this.opts.requiredJobNames } : {}),
    });
    this.lastVerdict = verdict;

    if (verdict.decision === 'pass') {
      return {
        state: 'settled',
        verdict: 'ci_green',
        outcome: 'ci_green',
        summary: verdict.summary,
        failedJobIds: verdict.failedJobIds,
        failedJobs: verdict.failedJobs,
        nonBlockingFailures: verdict.nonBlockingFailures,
        unexecutedManualJobs: verdict.unexecutedManualJobs,
        ...(verdict.pipelineId !== undefined ? { pipelineId: verdict.pipelineId } : {}),
        pipelineSha: pipeline.sha,
        status: pipeline.status,
      };
    }

    if (verdict.decision === 'fail') {
      let traceSummary: string | undefined;
      if (verdict.failedJobs.length > 0 && this.opts.fetchTraceText) {
        try {
          const rawTrace = await this.opts.fetchTraceText(verdict.failedJobs[0].id);
          traceSummary = extractTraceTail({ traceText: rawTrace, digester: this.opts.logDigester }).summary;
        } catch {
          traceSummary = undefined;
        }
      }
      return {
        state: 'settled',
        verdict: verdict.outcome === 'ci_infra_fail' ? 'ci_infra_fail' : 'ci_code_fail',
        outcome: verdict.outcome === 'ci_infra_fail' ? 'ci_infra_fail' : 'ci_code_fail',
        summary: verdict.summary,
        failedJobIds: verdict.failedJobIds,
        failedJobs: verdict.failedJobs,
        nonBlockingFailures: verdict.nonBlockingFailures,
        unexecutedManualJobs: verdict.unexecutedManualJobs,
        ...(verdict.pipelineId !== undefined ? { pipelineId: verdict.pipelineId } : {}),
        pipelineSha: pipeline.sha,
        status: pipeline.status,
        ...(traceSummary !== undefined ? { traceSummary } : {}),
      };
    }

    const normalizedPipeline = normalizeCiStatus(pipeline.status, { kind: 'pipeline' });
    const reason: CiTickWaiting['reason'] = normalizedPipeline.normalized === 'running'
      ? 'running'
      : verdict.requiredManualPendingJobs.length > 0
        ? 'manual_required'
        : 'queued';
    const intervalKind = reason === 'running' ? 'running' : 'queued';
    return {
      state: 'waiting',
      wakeAfterMs: this.computeIntervalMs(intervalKind, 0),
      consecutiveErrors: 0,
      reason,
      summary: verdict.summary,
    };
  }

  private handleTransientError(err: unknown): CiTickWaiting {
    this.consecutiveErrors += 1;
    const wakeAfterMs = this.computeIntervalMs('queued', this.consecutiveErrors);
    const msg = redactTokenText(err instanceof Error ? err.message : String(err), []);
    return {
      state: 'waiting',
      wakeAfterMs,
      consecutiveErrors: this.consecutiveErrors,
      reason: 'retrying_error',
      error: msg,
      summary: `Transient CI poll error (${msg}); pipeline terminal state unchanged, retry in ${wakeAfterMs}ms`,
    };
  }

  async run(options: { maxTicks?: number | undefined; signal?: AbortSignal | undefined } = {}): Promise<CiTickResult> {
    const sleep = this.opts.sleepFn ?? ((ms: number) => new Promise<void>((resolve) => { setTimeout(resolve, ms); }));
    const maxTicks = options.maxTicks ?? 1000;
    for (let i = 0; i < maxTicks; i += 1) {
      if (options.signal?.aborted) {
        return {
          state: 'settled',
          verdict: 'ci_timeout',
          outcome: 'ci_timeout',
          summary: 'CI watch aborted by caller signal',
          failedJobIds: [],
          failedJobs: [],
          nonBlockingFailures: [],
          unexecutedManualJobs: [],
          status: 'aborted',
        };
      }
      const result = await this.tick();
      if (result.state === 'settled') return result;
      await sleep(result.wakeAfterMs);
    }
    return {
      state: 'settled',
      verdict: 'ci_timeout',
      outcome: 'ci_timeout',
      summary: `CI watch reached maxTicks=${maxTicks} without green CI on ${this.expectedHeadSha}`,
      failedJobIds: this.lastVerdict?.failedJobIds ?? [],
      failedJobs: this.lastVerdict?.failedJobs ?? [],
      nonBlockingFailures: this.lastVerdict?.nonBlockingFailures ?? [],
      unexecutedManualJobs: this.lastVerdict?.unexecutedManualJobs ?? [],
      status: 'max_ticks',
    };
  }
}

export function createCiPoller(opts: CiPollerOptions): CiPoller {
  return new CiPoller(opts);
}

export function normalizeCiStatusForJob(rawStatus: string, allowFailure: boolean, kind: 'job' | 'pipeline' = 'job') {
  return normalizeCiStatus(rawStatus, { allowFailure, kind });
}

export type { CiJobLike, CiPipelineLike };
