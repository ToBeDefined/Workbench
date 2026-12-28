import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { randomUUID } from 'node:crypto';
import { JobRunner, type JobHandle, type JobResult } from '@wb/jobs/runner';
import type { EvidenceKind, VerificationEvidence } from '@wb/contracts/evidence';
import type { AcceptanceCriterion } from '@wb/contracts/acceptance';
import type { TaskSpec } from '@wb/contracts/task';
import type { WorkbenchDb } from '@wb/storage/db';
import { prepared } from '@wb/storage/projections';
import type { DaemonConfig } from '../config.js';

export interface VerificationCommandItem {
  criterionId: string;
  label: string;
  kind: EvidenceKind;
  required: boolean;
  argv: string[];
  timeoutMs: number;
}

export interface VerificationPlan {
  skip: boolean;
  skipReason?: string;
  commands: VerificationCommandItem[];
  nonCommandCriteria: Array<{ criterion: AcceptanceCriterion; required: boolean }>;
}

export interface CriterionRunResult {
  item: VerificationCommandItem;
  job: JobResult;
}

function clampTimeout(v: unknown, fallback = 120_000): number {
  const n = typeof v === 'number' && Number.isFinite(v) ? v : fallback;
  return Math.min(600_000, Math.max(1_000, Math.floor(n)));
}

export function detectDefaultTestArgv(worktreePath: string): string[] | null {
  try {
    const pkgPath = path.join(worktreePath, 'package.json');
    if (!fs.existsSync(pkgPath)) return null;
    const pkg = JSON.parse(fs.readFileSync(pkgPath, 'utf8')) as { scripts?: Record<string, unknown> };
    const t = pkg.scripts?.test;
    if (typeof t !== 'string' || !t.trim()) return null;
    if (/^node\s+--test\b/.test(t.trim())) return [process.execPath, '--test'];
    return ['npm', 'test'];
  } catch {
    return null;
  }
}

function mapCriterionEvidenceKind(kind: AcceptanceCriterion['kind']): EvidenceKind {
  if (kind === 'test') return 'unit_test';
  if (kind === 'build') return 'build';
  return 'command';
}

function criterionCommand(item: AcceptanceCriterion, worktreePath: string): { argv: string[]; timeoutMs: number } | null {
  const p = item.params ?? {};
  if (Array.isArray(p.argv) && p.argv.length > 0 && p.argv.every((x) => typeof x === 'string' && x.length > 0)) {
    return { argv: [...p.argv] as string[], timeoutMs: clampTimeout(p.timeoutMs) };
  }
  if (typeof p.command === 'string' && p.command.trim()) {
    return { argv: ['/bin/sh', '-c', p.command], timeoutMs: clampTimeout(p.timeoutMs) };
  }
  if (item.kind === 'test') {
    const def = detectDefaultTestArgv(worktreePath);
    if (def) return { argv: def, timeoutMs: clampTimeout(p.timeoutMs) };
  }
  return null;
}

export function resolveVerificationPlan(worktreePath: string, spec: TaskSpec): VerificationPlan {
  const nonCommandCriteria: VerificationPlan['nonCommandCriteria'] = [];
  const commands: VerificationCommandItem[] = [];

  const meta = spec.metadata ?? {};
  if (Array.isArray(meta.verifyCommands) && meta.verifyCommands.length > 0) {
    meta.verifyCommands.filter((x): x is string => typeof x === 'string' && x.trim().length > 0).forEach((cmd, idx) => {
      commands.push({
        criterionId: `meta-verify-${idx + 1}`,
        label: cmd.slice(0, 200),
        kind: 'command',
        required: true,
        argv: ['/bin/sh', '-c', cmd],
        timeoutMs: clampTimeout(meta.verifyTimeoutMs, 120_000),
      });
    });
    return { skip: commands.length === 0, commands, nonCommandCriteria };
  }

  if (spec.acceptanceContract) {
    for (const c of spec.acceptanceContract.criteria) {
      const executable = c.kind === 'command' || c.kind === 'test' || c.kind === 'build' || c.kind === 'job';
      if (executable) {
        const resolved = criterionCommand(c, worktreePath);
        if (resolved) {
          commands.push({
            criterionId: c.id,
            label: c.text.slice(0, 200),
            kind: mapCriterionEvidenceKind(c.kind),
            required: c.required,
            argv: resolved.argv,
            timeoutMs: resolved.timeoutMs,
          });
        } else if (c.required) {
          nonCommandCriteria.push({ criterion: c, required: c.required });
        }
      } else if (c.required) {
        nonCommandCriteria.push({ criterion: c, required: c.required });
      }
    }
    // Explicit acceptance contract: never silently skip if commands ended up empty; surface nonCommand criteria or fail closed.
    return { skip: false, commands, nonCommandCriteria };
  }

  if (meta.verifyOnSettle === false || !spec.cwd) {
    return { skip: true, skipReason: meta.verifyOnSettle === false ? 'verifyOnSettle_false' : 'no_explicit_cwd_and_no_contract', commands, nonCommandCriteria };
  }

  const def = detectDefaultTestArgv(worktreePath);
  if (def) {
    commands.push({
      criterionId: 'default-test',
      label: 'Repository default test command',
      kind: 'unit_test',
      required: true,
      argv: def,
      timeoutMs: clampTimeout(meta.verifyTimeoutMs, 120_000),
    });
  }
  return { skip: commands.length === 0, ...(commands.length === 0 ? { skipReason: 'no_oracle_detected' } : {}), commands, nonCommandCriteria };
}

export class AcceptanceRunner {
  private readonly db: WorkbenchDb;
  private readonly cfg: DaemonConfig;
  private readonly jobRunner: JobRunner;
  private readonly maxParallel: number;
  private activeRunning = 0;
  private readonly queue: Array<() => void> = [];
  private readonly activeHandles = new Map<string, JobHandle>();
  private stopping = false;

  constructor(db: WorkbenchDb, cfg: DaemonConfig, opts: { maxParallelVerifications?: number } = {}) {
    this.db = db;
    this.cfg = cfg;
    this.maxParallel = Math.max(1, opts.maxParallelVerifications ?? 2);
    this.jobRunner = new JobRunner({
      spoolDir: path.join(cfg.stateDir, 'job-spool'),
      killGraceMs: 1_500,
      stdioDrainGraceMs: 500,
    });
  }

  get runningCount(): number {
    return this.activeRunning;
  }

  private async acquireSlot(): Promise<() => void> {
    if (this.activeRunning >= this.maxParallel) {
      await new Promise<void>((resolve) => { this.queue.push(resolve); });
    }
    this.activeRunning += 1;
    return () => {
      this.activeRunning = Math.max(0, this.activeRunning - 1);
      const next = this.queue.shift();
      if (next) next();
    };
  }

  async runOne(input: {
    item: VerificationCommandItem;
    worktreePath: string;
    baseSha?: string;
    taskId: string;
    bindingId?: string;
    treeHashBefore?: string;
    treeHashAfter?: string;
  }): Promise<CriterionRunResult> {
    const release = await this.acquireSlot();
    const jobId = `job_${randomUUID().replace(/-/g, '').slice(0, 18)}`;
    const now = Date.now();

    try {
      if (this.stopping) {
        throw new Error('verification runner stopping');
      }
      prepared(
        this.db,
        `INSERT INTO jobs (id, kind, lane, status, pid, pgid, cwd, argv_json, timeout_ms, started_at, owner_task_id, owner_binding_id, tree_hash_before)
         VALUES (?, 'verification', 'verify', 'running', NULL, NULL, ?, ?, ?, ?, ?, ?, ?)`,
      ).run(jobId, input.worktreePath, JSON.stringify(input.item.argv), input.item.timeoutMs, now, input.taskId, input.bindingId ?? null, input.treeHashBefore ?? null);

      const nodeDir = path.dirname(process.execPath);
      const pathEnv = `${nodeDir}:${process.env.PATH || '/usr/bin:/bin:/opt/homebrew/bin'}`;
      const handle = this.jobRunner.start({
        id: jobId,
        kind: 'verification',
        argv: input.item.argv,
        cwd: input.worktreePath,
        timeoutMs: input.item.timeoutMs,
        maxInlineBytes: 24 * 1024,
        env: {
          PATH: pathEnv,
          HOME: this.cfg.workbenchHome,
          TMPDIR: os.tmpdir(),
          CI: '1',
          GIT_CONFIG_NOSYSTEM: '1',
          GIT_TERMINAL_PROMPT: '0',
          GIT_PAGER: 'cat',
          NO_COLOR: '1',
        },
      });
      this.activeHandles.set(jobId, handle);
      const procInfo = this.jobRunner.getProcessInfo(jobId);
      if (procInfo) {
        prepared(this.db, 'UPDATE jobs SET pid = ?, pgid = ? WHERE id = ?').run(procInfo.pid, procInfo.pgid, jobId);
      }

      const result = await handle.done;
      this.activeHandles.delete(jobId);
      prepared(
        this.db,
        `UPDATE jobs SET status = ?, ended_at = ?, exit_code = ?, signal = ?, stdout_sha256 = ?, stderr_sha256 = ?, tree_hash_after = ?, error_json = ? WHERE id = ?`,
      ).run(
        result.status,
        result.endedAt,
        result.exitCode,
        result.signal,
        result.stdoutSha256,
        result.stderrSha256,
        input.treeHashAfter ?? null,
        result.error ? JSON.stringify({ error: result.error.slice(0, 500) }) : null,
        jobId,
      );
      return { item: input.item, job: result };
    } finally {
      release();
    }
  }

  async runAll(inputs: Parameters<AcceptanceRunner['runOne']>[0][]): Promise<CriterionRunResult[]> {
    return Promise.all(inputs.map((i) => this.runOne(i)));
  }

  async stopAll(): Promise<void> {
    this.stopping = true;
    for (const [, h] of this.activeHandles) {
      try { await h.cancel('daemon shutting down'); } catch {}
    }
    try { await this.jobRunner.terminateAllActive(); } catch {}
    this.activeHandles.clear();
  }

  static evidenceVerdictForResult(r: CriterionRunResult): 'pass' | 'fail' | 'inconclusive' | 'infrastructure_error' {
    if (r.job.status === 'succeeded' && r.job.exitCode === 0) return 'pass';
    if (r.job.status === 'cancelled') return 'inconclusive';
    if (r.job.status === 'spawn_error') return 'infrastructure_error';
    return 'fail';
  }
}

export type { VerificationEvidence };
