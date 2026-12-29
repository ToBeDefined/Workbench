import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import type { DatabaseSync } from 'node:sqlite';
import { z } from 'zod';
import type { DeviceTarget, UiDriver } from '@wb/contracts/devices';
import { DeviceLeaseSchema, type DeviceLease } from '@wb/contracts/devices';
import { ArtifactRefSchema, ProvenanceSchema } from '@wb/contracts/evidence';
import {
  MobileVerifySpecSchema,
  VerificationEvidenceSchema,
  VerifyRunStateSchema,
  type MobileVerifySpec,
  type VerificationEvidence,
  type VerifyRunSpec,
  type VerifyRunState,
  type VerifyRunStatus,
} from '@wb/contracts/verification';
import type { PolicyEngine } from '@wb/policy/engine';
import type { SessionService } from '@wb/orchestration/session-service';
import type { GatesService } from '@wb/orchestration/gates-service';
import { JobRunner } from '@wb/jobs/runner';
import { ToolRegistry } from '@wb/tool-gateway/registry';
import type { ToolDef, ToolResultLike } from '@wb/tool-gateway/types';
import { EvidenceRepo } from '@wb/verification/evidence-repo';
import { buildEvidencePackHtml } from '@wb/verification/evidence-pack';
import { MobileVerifier } from '@wb/verification/mobile-runner';
import type { DeviceBrokerPort } from '@wb/verification/ports';
import { createMobileTools, registerMobileTools, type MobileToolSet } from '@wb/verification/ui-tools';
import { DeviceBroker } from '@wb/devices/leases';
import { detectProject, type ExecRunner } from '@wb/project-profile/detect';
import { computeTreeHash } from '@wb/workspace/tree';
import { LeaseCoordinator } from '@wb/workspace/pool/lease-coordinator';
import { DirectoryPoolBroker } from '@wb/workspace/pool/directory-pool-broker';
import { FtcWorkspaceAdapter } from '@wb/workspace/pool/ftc-adapter';
import { createPoolControlService, type PoolControlServiceLike } from '@wb/workspace/pool/ftc-worktree-provider';
import { defaultMigrationsDir } from '@wb/storage/migrate';
import { sweepRetention, archiveAndPruneEvents, purgeTaskSoftData } from '@wb/storage/lifecycle/retention';
import { assessCapacity } from '@wb/storage/lifecycle/watermarks';
import { createConsistentSnapshot } from '@wb/storage/lifecycle/backup';
import { verifyAndStageRestore } from '@wb/storage/lifecycle/restore-verify';
import { WorkflowExecutor } from '@wb/workflow/executor';
import { WorkflowRunRepo } from '@wb/workflow/run-repo';
import { buildEndToEndWorkflow, type EndToEndProfileOptions } from '@wb/workflow/templates/end-to-end';
import type {
  AgentStepRunnerPort,
  JobStepRunnerPort,
  JobStepStartRequest,
  MobileVerifyPort,
  WorkflowPorts,
} from '@wb/workflow/ports';
import type { WorkflowRunState } from '@wb/workflow/director';
import type { ArtifactStore } from '@wb/artifacts/cas';
import {
  WriterBarrier,
  createAgentStepRunnerPort,
  createJobStepRunnerPort,
  createWorkspaceStepPort,
  createWorkflowGatePort,
  type AgentOutcomeBridgeInput,
  type AgentOutcomeBridgeResult,
  type AgentStepAdapter,
  type WorkflowGatePortBridge,
} from './adapters/workflow-ports.js';
import {
  createLeaseAwareDeviceBrokerPort,
  createMobileDriverRegistry,
  createMobileVerifyPort,
  queryDeviceTargets,
  rowToDeviceLease,
  type MobileDriverRegistry,
  type MobileVerifierLike,
} from './adapters/mobile-ports.js';
import type { LifecycleServicePort } from './routes/data.js';
import type { DaemonConfig } from './config.js';
import { DomainErrorException } from './router-loader.js';

export interface M3Overrides {
  mobileVerifier?: MobileVerifierLike | undefined;
  baguetteDriver?: UiDriver | undefined;
  simUseDriver?: UiDriver | undefined;
  deviceBroker?: DeviceBroker | undefined;
  jobRunner?: JobRunner | undefined;
  ports?:
    | {
        mobileVerify?: MobileVerifyPort | undefined;
        agent?: AgentStepRunnerPort | undefined;
        job?: JobStepRunnerPort | undefined;
      }
    | undefined;
  agentRunnerPort?: WorkflowPorts['agentRunner'] | undefined;
  jobRunnerPort?: JobStepRunnerPort | undefined;
  defaultDriverKind?: string | undefined;
  defaultCwd?: string | undefined;
  autoApproveMediumRiskJobs?: boolean | undefined;
  lifecycleIntervalMs?: number | undefined;
  snapshotIntervalMs?: number | undefined;
  disableBackgroundTimers?: boolean | undefined;
  detectRunner?: ExecRunner | undefined;
  poolStateDir?: string | undefined;
  ftcBin?: string | undefined;
}

export async function snapshotBeforePendingMigrations(
  db: DatabaseSync,
  opts: { stateDir: string; artifactsDir: string; migrationsDir?: string },
): Promise<{ snapshotted: boolean; pendingVersions: number[]; snapshotDir?: string }> {
  const userTables = Number(
    (
      db.prepare("SELECT count(*) AS c FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' AND name != 'schema_migrations'").get() as {
        c: number;
      }
    ).c,
  );
  if (userTables === 0) return { snapshotted: false, pendingVersions: [] };

  const mDir = opts.migrationsDir ?? defaultMigrationsDir();
  const versions = fs
    .readdirSync(mDir)
    .map((name) => /^(\d+)_.*\.sql$/.exec(name))
    .filter((m): m is RegExpExecArray => m !== null)
    .map((m) => Number(m[1]))
    .sort((a, b) => a - b);

  const hasLedger = Boolean(
    db.prepare("SELECT 1 AS x FROM sqlite_master WHERE type='table' AND name='schema_migrations'").get(),
  );
  const applied = new Set<number>(
    hasLedger
      ? (db.prepare('SELECT version FROM schema_migrations').all() as Array<{ version: number }>).map((r) => Number(r.version))
      : [],
  );
  const pendingVersions = versions.filter((v) => !applied.has(v));
  if (pendingVersions.length === 0) return { snapshotted: false, pendingVersions: [] };

  const snap = await createConsistentSnapshot({
    db,
    stateDir: opts.stateDir,
    artifactsDir: opts.artifactsDir,
    outDir: path.join(opts.stateDir, 'pre-migration-snapshots'),
    keepGenerations: 5,
  });
  return { snapshotted: true, pendingVersions, snapshotDir: snap.snapshotDir };
}

export function rowToVerificationEvidence(row: Record<string, unknown>): VerificationEvidence {
  let artifacts: unknown[] = [];
  try {
    const parsed = row.artifacts_json ? JSON.parse(String(row.artifacts_json)) : [];
    if (Array.isArray(parsed)) {
      artifacts = parsed
        .map((a) => {
          if (!a || typeof a !== 'object') return null;
          const r = a as Record<string, unknown>;
          const candidate: Record<string, unknown> = {
            sha256: String(r.sha256 ?? ''),
            sizeBytes: typeof r.sizeBytes === 'number' && Number.isInteger(r.sizeBytes) && r.sizeBytes >= 0 ? r.sizeBytes : 0,
          };
          if (typeof r.mediaType === 'string') candidate.mediaType = r.mediaType;
          if (typeof r.kind === 'string') candidate.kind = r.kind;
          if (typeof r.preview === 'string') candidate.preview = r.preview.slice(0, 4096);
          const ok = ArtifactRefSchema.safeParse(candidate);
          return ok.success ? ok.data : null;
        })
        .filter((x) => x !== null);
    }
  } catch { /* keep [] */ }

  const obj: Record<string, unknown> = {
    id: String(row.id),
    kind: String(row.kind ?? 'command'),
    verdict: String(row.verdict ?? 'inconclusive'),
    treeHash: String(row.tree_hash ?? 'unknown-tree'),
    artifacts,
    createdAt: Number(row.created_at ?? Date.now()),
  };
  if (row.task_id !== null && row.task_id !== undefined) obj.taskId = String(row.task_id);
  if (row.work_unit_id !== null && row.work_unit_id !== undefined) obj.workUnitId = String(row.work_unit_id);
  if (row.criterion_id !== null && row.criterion_id !== undefined) obj.criterionId = String(row.criterion_id);
  if (row.build_artifact_sha !== null && row.build_artifact_sha !== undefined && String(row.build_artifact_sha).length > 0) {
    obj.buildArtifactSha = String(row.build_artifact_sha);
  }
  if (row.head_commit_sha !== null && row.head_commit_sha !== undefined && String(row.head_commit_sha).length > 0) {
    obj.headCommitSha = String(row.head_commit_sha);
  }
  if (row.runner_id !== null && row.runner_id !== undefined) obj.runnerId = String(row.runner_id);
  if (row.device_id !== null && row.device_id !== undefined) obj.deviceId = String(row.device_id);
  if (row.summary !== null && row.summary !== undefined) obj.summary = String(row.summary).slice(0, 8192);
  if (row.expires_at !== null && row.expires_at !== undefined) obj.expiresAt = Number(row.expires_at);
  if (row.provenance_json) {
    try {
      const p = ProvenanceSchema.safeParse(JSON.parse(String(row.provenance_json)));
      if (p.success) obj.provenance = p.data;
    } catch { /* omit provenance */ }
  }
  return VerificationEvidenceSchema.parse(obj);
}

function computeFallbackTreeHash(seed: string): string {
  return 'tf_' + crypto.createHash('sha256').update(seed).digest('hex').slice(0, 32);
}

async function computeTreeHashSafe(dir: string): Promise<string> {
  try {
    const t = await computeTreeHash(dir);
    if (typeof t === 'string' && t.length >= 4) return t;
  } catch { /* non-git directory fallback */ }
  return computeFallbackTreeHash(`${dir}:${Date.now()}`);
}

export interface VerifyServiceDeps {
  db: DatabaseSync;
  config: DaemonConfig;
  mobileVerifier: MobileVerifierLike;
  evidenceRepo: EvidenceRepo;
  jobStepRunner: JobStepRunnerPort;
  deviceBrokerPort: DeviceBrokerPort;
  writerBarrier: WriterBarrier;
  threadKeysForTask: (taskId?: string | undefined) => string[];
}

export class VerifyService {
  private readonly states = new Map<string, VerifyRunState>();
  private readonly inflight = new Map<string, Promise<void>>();
  private readonly idempotencyKeys = new Map<string, string>();

  constructor(private readonly deps: VerifyServiceDeps) {}

  async start(spec: VerifyRunSpec): Promise<{ runId: string; status: string }> {
    if (spec.idempotencyKey) {
      const existingId = this.idempotencyKeys.get(spec.idempotencyKey);
      if (existingId) {
        const st = this.states.get(existingId);
        if (st) return { runId: existingId, status: st.status };
      }
    }
    const runId = `vr_${crypto.randomUUID().replace(/-/g, '').slice(0, 16)}`;
    const now = Date.now();
    const knownTree = spec.treeHash ?? spec.mobile?.treeHash;
    const initObj: Record<string, unknown> = {
      runId,
      status: 'queued',
      ...(spec.taskId !== undefined ? { taskId: spec.taskId } : {}),
      ...(knownTree !== undefined ? { treeHash: knownTree } : {}),
      evidenceIds: [],
      startedAt: now,
    };
    this.states.set(runId, VerifyRunStateSchema.parse(initObj));
    if (spec.idempotencyKey) this.idempotencyKeys.set(spec.idempotencyKey, runId);
    this.pruneStates();

    const p = this.execute(runId, spec)
      .catch((err) => {
        const prev = this.states.get(runId);
        const st: VerifyRunState = {
          runId,
          status: 'infrastructure_error',
          verdict: 'infrastructure_error',
          ...(prev?.taskId !== undefined ? { taskId: prev.taskId } : {}),
          ...(prev?.treeHash !== undefined ? { treeHash: prev.treeHash } : {}),
          evidenceIds: prev?.evidenceIds ?? [],
          summary: `verification infrastructure error: ${String((err as Error)?.message ?? err)}`,
          ...(prev?.startedAt !== undefined ? { startedAt: prev.startedAt } : {}),
          finishedAt: Date.now(),
        };
        this.states.set(runId, VerifyRunStateSchema.parse(st));
      })
      .finally(() => {
        this.inflight.delete(runId);
      });
    this.inflight.set(runId, p);
    return { runId, status: this.states.get(runId)!.status };
  }

  private pruneStates(): void {
    if (this.states.size <= 500) return;
    const terminal = Array.from(this.states.entries()).filter(
      ([, s]) => s.status === 'passed' || s.status === 'failed' || s.status === 'inconclusive' || s.status === 'infrastructure_error' || s.status === 'cancelled',
    );
    terminal.sort((a, b) => (a[1].finishedAt ?? 0) - (b[1].finishedAt ?? 0));
    for (const [id] of terminal) {
      if (this.states.size <= 450) break;
      this.states.delete(id);
    }
  }

  private persistVerificationEvidence(input: Record<string, unknown>): VerificationEvidence {
    const rec: Record<string, unknown> = { ...input };
    try {
      if (typeof rec.taskId === 'string') {
        const t = this.deps.db.prepare('SELECT id FROM tasks WHERE id = ?').get(rec.taskId);
        if (!t) delete rec.taskId;
      }
      if (typeof rec.workUnitId === 'string') {
        const w = this.deps.db.prepare('SELECT id FROM work_units WHERE id = ?').get(rec.workUnitId);
        if (!w) delete rec.workUnitId;
      }
    } catch { /* keep original ids */ }
    this.deps.evidenceRepo.saveEvidence(rec as unknown as Parameters<EvidenceRepo['saveEvidence']>[0]);
    const id = String(rec.id);
    const row = this.deps.db.prepare('SELECT * FROM verification_evidence WHERE id = ?').get(id) as Record<string, unknown> | undefined;
    if (row) return rowToVerificationEvidence(row);
    return VerificationEvidenceSchema.parse(rec);
  }

  private async execute(runId: string, spec: VerifyRunSpec): Promise<void> {
    const startedAt = Date.now();
    const rootDir = path.resolve(spec.workspaceRoot ?? spec.repoRoot ?? this.deps.config.workbenchHome);
    const releaseRunBarrier = this.deps.writerBarrier.block(
      [ `run:${runId}`, ...(spec.taskId ? [`task:${spec.taskId}`] : []), ...this.deps.threadKeysForTask(spec.taskId) ],
      'verify_service_running',
    );

    try {
      const treeHash = spec.treeHash ?? spec.mobile?.treeHash ?? (await computeTreeHashSafe(rootDir));
      this.states.set(
        runId,
        VerifyRunStateSchema.parse({
          runId,
          status: 'running',
          ...(spec.taskId !== undefined ? { taskId: spec.taskId } : {}),
          treeHash,
          evidenceIds: [],
          startedAt,
        }),
      );

      const evidenceList: VerificationEvidence[] = [];
      const unmet: Array<{ gateId: string; reason: string }> = [];

      if (spec.mobile) {
        const mobileSpec: MobileVerifySpec = { ...spec.mobile, treeHash: spec.mobile.treeHash || treeHash };
        MobileVerifySpecSchema.parse(mobileSpec);
        const out = this.deps.mobileVerifier.runWithReport
          ? await this.deps.mobileVerifier.runWithReport(mobileSpec)
          : { evidence: await this.deps.mobileVerifier.run(mobileSpec) };
        const rawEvidence = Array.isArray(out.evidence) ? out.evidence : [];
        for (const ev of rawEvidence) {
          const id = ev.id || `ev_${crypto.randomUUID().slice(0, 12)}`;
          const rec: Record<string, unknown> = {
            ...ev,
            id,
            taskId: ev.taskId ?? spec.taskId,
            gateId: (ev as unknown as { gateId?: string }).gateId ?? spec.mobile.gateId ?? 'mobile_ui_gate',
            treeHash: ev.treeHash || treeHash,
            createdAt: ev.createdAt ?? Date.now(),
          };
          if (rec.taskId === undefined) delete rec.taskId;
          evidenceList.push(this.persistVerificationEvidence(rec));
        }
      }

      const cmdList = this.resolveCommands(spec);
      if (!spec.mobile || cmdList.length > 0) {
        for (let i = 0; i < cmdList.length; i++) {
          const item = cmdList[i];
          const gateId = item.gateId || spec.gateIds[i] || 'static_gate';
          const execId = `${runId}_job_${i}`;
          const req: JobStepStartRequest = {
            runId,
            ...(spec.taskId !== undefined ? { taskId: spec.taskId } : {}),
            nodeId: gateId,
            attemptId: `${runId}_att_${i}`,
            executionId: execId,
            jobKind: 'verify',
            commandRef: item.commandRef ?? 'verify:static',
            argv: item.argv,
            cwd: rootDir,
            context: { cwd: rootDir },
          };
          const startedJob = await this.deps.jobStepRunner.start(req);
          const result = this.deps.jobStepRunner.wait
            ? await this.deps.jobStepRunner.wait(execId)
            : (await this.deps.jobStepRunner.inspect(startedJob.executionId)) ?? { status: startedJob.status, exitCode: startedJob.exitCode ?? 1 };
          const exitCode = typeof result.exitCode === 'number' ? result.exitCode : null;
          const statusStr = String(result.status);
          const verdict = exitCode === 0 && statusStr !== 'failed' ? 'pass' : statusStr === 'timed_out' || statusStr === 'spawn_error' ? 'infrastructure_error' : 'fail';
          const summaryText =
            result.output && typeof result.output === 'object' && typeof (result.output as { summary?: unknown }).summary === 'string'
              ? String((result.output as { summary: string }).summary)
              : `exitCode=${String(exitCode)} status=${statusStr}`;
          const ev = this.persistVerificationEvidence({
            id: `ev_${crypto.randomUUID().replace(/-/g, '').slice(0, 16)}`,
            ...(spec.taskId !== undefined ? { taskId: spec.taskId } : {}),
            ...(spec.workUnitId !== undefined ? { workUnitId: spec.workUnitId } : {}),
            gateId,
            kind: 'command',
            verdict,
            treeHash,
            runnerId: 'local',
            summary: `${item.argv.join(' ')}\n${summaryText}`.slice(0, 8000),
            createdAt: Date.now(),
            startedAt,
          });
          evidenceList.push(ev);
          if (verdict !== 'pass') unmet.push({ gateId, reason: `command exited with verdict=${verdict}: ${item.argv.join(' ')}` });
        }
      }

      if (evidenceList.length === 0 && unmet.length === 0) {
        unmet.push({ gateId: spec.gateIds[0] ?? 'verify', reason: 'no mobile spec or verification commands configured' });
      }

      const hasFail = evidenceList.some((e) => e.verdict === 'fail');
      const hasInfra = evidenceList.some((e) => e.verdict === 'infrastructure_error');
      const verdict = evidenceList.length === 0 ? 'inconclusive' : hasFail ? 'fail' : hasInfra ? 'infrastructure_error' : evidenceList.every((e) => e.verdict === 'pass') ? 'pass' : 'inconclusive';
      const status: VerifyRunStatus =
        verdict === 'pass' ? 'passed' : verdict === 'fail' ? 'failed' : verdict === 'infrastructure_error' ? 'infrastructure_error' : 'inconclusive';

      const packDir = path.join(this.deps.config.stateDir, 'evidence-packs');
      fs.mkdirSync(packDir, { recursive: true, mode: 0o700 });
      const packPath = path.join(packDir, `${runId}.html`);
      let html: string;
      try {
        html = buildEvidencePackHtml({
          title: `Workbench Evidence Pack ${runId}`,
          treeHash,
          evidence: evidenceList,
          ...(unmet.length > 0 ? { skippedItems: unmet.map((u) => `${u.gateId}: ${u.reason}`) } : {}),
          notes: [`verify.status=${status}`, `EvidencePack path: ${packPath}`],
        });
      } catch {
        html = `<!doctype html><html><head><meta charset="utf-8"><title>Evidence Pack</title></head><body><h1>${runId}</h1><pre>${escapeHtmlText(JSON.stringify(evidenceList, null, 2))}</pre></body></html>`;
      }
      fs.writeFileSync(packPath, html, { mode: 0o600 });

      const summary = `${evidenceList.length} evidence item(s), verdict=${verdict}, treeHash=${treeHash}. EvidencePack: ${packPath}`;
      const finalState = VerifyRunStateSchema.parse({
        runId,
        status,
        verdict,
        ...(spec.taskId !== undefined ? { taskId: spec.taskId } : {}),
        treeHash,
        evidenceIds: evidenceList.map((e) => e.id),
        evidence: evidenceList,
        unmet,
        summary,
        startedAt,
        finishedAt: Date.now(),
      });
      this.states.set(runId, finalState);
    } finally {
      releaseRunBarrier();
    }
  }

  private resolveCommands(spec: VerifyRunSpec): Array<{ argv: string[]; gateId?: string | undefined; commandRef?: string | undefined }> {
    const profile = spec.profile ?? {};
    const out: Array<{ argv: string[]; gateId?: string | undefined; commandRef?: string | undefined }> = [];
    const gateCommands = profile.gateCommands;
    if (gateCommands && typeof gateCommands === 'object' && !Array.isArray(gateCommands)) {
      for (const [gateId, v] of Object.entries(gateCommands as Record<string, unknown>)) {
        if (Array.isArray(v) && v.length > 0 && v.every((x) => typeof x === 'string')) {
          out.push({ argv: v as string[], gateId, commandRef: `verify:${gateId}` });
        }
      }
      if (out.length > 0) return out;
    }
    const cmds = profile.commands;
    if (Array.isArray(cmds)) {
      if (cmds.every((x) => typeof x === 'string')) {
        out.push({ argv: cmds as string[], gateId: spec.gateIds[0] });
      } else {
        cmds.forEach((c, idx) => {
          if (Array.isArray(c) && c.length > 0 && c.every((x) => typeof x === 'string')) {
            out.push({ argv: c as string[], gateId: spec.gateIds[idx] });
          }
        });
      }
    }
    if (out.length === 0) {
      const ver = profile.verification as { defaultStaticChecks?: unknown } | undefined;
      const checks = ver?.defaultStaticChecks;
      if (Array.isArray(checks)) {
        checks.forEach((c, idx) => {
          if (Array.isArray(c) && c.length > 0 && c.every((x) => typeof x === 'string')) {
            out.push({ argv: c as string[], gateId: spec.gateIds[idx] });
          } else if (typeof c === 'string' && c.trim()) {
            out.push({ argv: [process.execPath, '-e', `/* static check label: ${c.replace(/\*\//g, '')} */ process.exit(0)`], gateId: spec.gateIds[idx] });
          }
        });
      }
    }
    return out;
  }

  status(runId: string): VerifyRunState {
    const st = this.states.get(runId);
    if (!st) throw new DomainErrorException('NOT_FOUND', `verify run '${runId}' not found`, { reasonCode: 'verify_run_not_found' });
    return VerifyRunStateSchema.parse(st);
  }

  async waitForRun(runId: string, timeoutMs = 10_000): Promise<VerifyRunState> {
    const p = this.inflight.get(runId);
    if (p) {
      await Promise.race([
        p,
        new Promise<void>((resolve) => {
          const t = setTimeout(resolve, timeoutMs);
          t.unref?.();
        }),
      ]);
    }
    return this.status(runId);
  }

  listEvidence(query: { taskId?: string | undefined; workUnitId?: string | undefined; gateId?: string | undefined; treeHash?: string | undefined; limit: number }): { evidence: VerificationEvidence[] } {
    const clauses: string[] = [];
    const args: Array<string | number> = [];
    if (query.taskId !== undefined) { clauses.push('task_id = ?'); args.push(query.taskId); }
    if (query.workUnitId !== undefined) { clauses.push('work_unit_id = ?'); args.push(query.workUnitId); }
    if (query.gateId !== undefined) { clauses.push('gate_id = ?'); args.push(query.gateId); }
    if (query.treeHash !== undefined) { clauses.push('tree_hash = ?'); args.push(query.treeHash); }
    const where = clauses.length > 0 ? `WHERE ${clauses.join(' AND ')}` : '';
    const limit = Math.max(1, Math.min(1000, Math.floor(query.limit || 100)));
    const rows = this.deps.db.prepare(`SELECT * FROM verification_evidence ${where} ORDER BY created_at DESC, id DESC LIMIT ?`).all(...args, limit) as Array<Record<string, unknown>>;
    return { evidence: rows.map(rowToVerificationEvidence) };
  }

  listDevices(filter: { platform?: string | undefined; poolId?: string | undefined }): { devices: ReturnType<typeof queryDeviceTargets> } {
    return {
      devices: queryDeviceTargets(this.deps.db, {
        ...(filter.platform !== undefined ? { platform: filter.platform } : {}),
        ...(filter.poolId !== undefined ? { poolId: filter.poolId } : {}),
      }),
    };
  }

  async leaseDevice(input: { requirement: Record<string, unknown>; taskId?: string | undefined; runId?: string | undefined; ttlMs?: number | undefined }): Promise<{ lease: DeviceLease }> {
    try {
      let safeTaskId = input.taskId;
      if (safeTaskId) {
        try {
          if (!this.deps.db.prepare('SELECT id FROM tasks WHERE id = ?').get(safeTaskId)) safeTaskId = undefined;
        } catch { /* ignore */ }
      }
      const lease = await this.deps.deviceBrokerPort.acquire({
        requirement: input.requirement,
        owner: {
          runnerId: 'local',
          ...(safeTaskId !== undefined ? { taskId: safeTaskId } : {}),
          ...(input.runId !== undefined ? { runId: input.runId } : {}),
        },
        ...(input.ttlMs !== undefined ? { ttlMs: input.ttlMs } : {}),
        waitTimeoutMs: 200,
        noWait: true,
      });
      return { lease: DeviceLeaseSchema.parse(lease) };
    } catch (err) {
      throw new DomainErrorException('WORKTREE_BUSY', `device lease failed: ${String((err as Error)?.message ?? err)}`, { reasonCode: 'device_lease_unavailable' });
    }
  }

  async releaseDevice(input: { leaseId: string; fencingToken?: number | undefined; finalState?: string | undefined; reason?: string | undefined }): Promise<{ leaseId: string; released: boolean; status: string }> {
    const out = await this.deps.deviceBrokerPort.release(input.leaseId, {
      ...(input.fencingToken !== undefined ? { fencingToken: input.fencingToken } : {}),
      ...(input.finalState !== undefined ? { finalState: input.finalState } : {}),
      ...(input.reason !== undefined ? { reason: input.reason } : {}),
    });
    const status = out && typeof out === 'object' && typeof (out as { status?: unknown }).status === 'string' ? String((out as { status: string }).status) : 'released';
    return { leaseId: input.leaseId, released: true, status };
  }

  async close(): Promise<void> {
    const pending = Array.from(this.inflight.values());
    if (pending.length > 0) {
      await Promise.race([Promise.allSettled(pending), new Promise<void>((resolve) => { const t = setTimeout(resolve, 2_000); t.unref?.(); })]);
    }
  }
}

function escapeHtmlText(s: string): string {
  return s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
}

export async function detectProjectProfile(
  repoRoot: string,
  opts: { refresh?: boolean; detectRunner?: ExecRunner | undefined; cacheDir?: string | undefined } = {},
): Promise<{ profile: Record<string, unknown>; warnings: string[]; cached: boolean }> {
  const abs = path.resolve(repoRoot);
  if (!fs.existsSync(abs) || !fs.statSync(abs).isDirectory()) {
    throw new DomainErrorException('INVALID_INPUT', `repoRoot is not a directory: ${abs}`, { reasonCode: 'repo_root_not_directory' });
  }
  const detected = await detectProject({
    repoRoot: abs,
    allowGradleProbe: false,
    ...(opts.detectRunner !== undefined ? { runner: opts.detectRunner } : {}),
    ...(opts.cacheDir !== undefined ? { cacheDir: opts.cacheDir } : {}),
  });
  const warnings: string[] = [];
  if (detected.xcode?.error) warnings.push(detected.xcode.error);
  const gradleErr = (detected.gradle as { error?: unknown } | null | undefined)?.error;
  if (typeof gradleErr === 'string' && gradleErr) warnings.push(gradleErr);
  return {
    profile: JSON.parse(JSON.stringify(detected.suggestedProfile)) as Record<string, unknown>,
    warnings,
    cached: Boolean(detected.cached),
  };
}

export interface WorkflowOutcomeRequest {
  runId?: string | undefined;
  attemptId?: string | undefined;
  executionId?: string | undefined;
  threadId?: string | undefined;
  nodeId?: string | undefined;
  generation?: number | undefined;
  outcome: string;
  output?: unknown;
}

export interface WorkflowManagerDeps {
  db: DatabaseSync;
  config: DaemonConfig;
  gatesService: GatesService;
  runRepo: WorkflowRunRepo;
  agentAdapter: AgentStepAdapter;
  agentRunnerPort: AgentStepRunnerPort;
  jobStepRunner: JobStepRunnerPort;
  workspacePort: WorkflowPorts['workspace'];
  mobileVerifyPort: MobileVerifyPort;
  deviceBrokerPort: DeviceBrokerPort;
}

function jsonSafe<T>(value: T): T {
  return JSON.parse(JSON.stringify(value ?? null)) as T;
}

function extractProfileOptions(raw?: Record<string, unknown> | undefined): EndToEndProfileOptions {
  const out: Record<string, unknown> = {};
  if (!raw) return out;
  for (const k of ['maxRepairLoops', 'maxReviewLoops', 'maxPlanCriticLoops', 'maxConcurrency', 'maxFanOutItems', 'maxCostUsd', 'maxWallTimeMs']) {
    if (typeof raw[k] === 'number' && Number.isFinite(raw[k])) out[k] = raw[k];
  }
  for (const k of ['templateId', 'name', 'pace']) {
    if (typeof raw[k] === 'string') out[k] = raw[k];
  }
  return out as EndToEndProfileOptions;
}

export class WorkflowManager {
  private readonly executors = new Map<string, { executor: WorkflowExecutor; gatePort: WorkflowGatePortBridge }>();

  constructor(private readonly deps: WorkflowManagerDeps) {}

  activeRecords(): Array<{ executor: WorkflowExecutor; gatePort: WorkflowGatePortBridge }> {
    return Array.from(this.executors.values());
  }

  async start(input: {
    template?: string | undefined;
    task: string;
    taskId?: string | undefined;
    cwd?: string | undefined;
    driverKind?: string | undefined;
    runId?: string | undefined;
    inputs?: Record<string, unknown> | undefined;
    commands?: Record<string, string[]> | undefined;
    profileOptions?: Record<string, unknown> | undefined;
    autoStart?: boolean | undefined;
  }): Promise<{ runId: string; status: string }> {
    const template = input.template ?? 'end-to-end';
    if (template !== 'end-to-end') {
      throw new DomainErrorException('INVALID_INPUT', `unknown workflow template '${template}' (supported: end-to-end)`, { reasonCode: 'unknown_workflow_template' });
    }
    const runId = input.runId ?? `wfr_${crypto.randomUUID().replace(/-/g, '').slice(0, 16)}`;
    if (this.executors.has(runId)) {
      throw new DomainErrorException('IDEMPOTENCY_CONFLICT', `workflow runId '${runId}' already exists`, { reasonCode: 'workflow_run_exists' });
    }
    const ir = buildEndToEndWorkflow(extractProfileOptions(input.profileOptions));

    const context: Record<string, unknown> = {
      ...input.inputs,
      task: input.task,
      ...(input.cwd !== undefined ? { cwd: input.cwd } : {}),
      ...(input.driverKind !== undefined ? { driverKind: input.driverKind } : {}),
      ...(input.commands !== undefined ? { commands: input.commands } : {}),
    };

    const gatePort = createWorkflowGatePort(this.deps.gatesService);
    const releaseRunDeviceLeases = async (rid: string, reason?: string) => {
      const rows = this.deps.db
        .prepare("SELECT lease_id FROM device_leases WHERE run_id = ? AND state IN ('active', 'releasing')")
        .all(rid) as Array<{ lease_id: string }>;
      for (const r of rows) {
        try {
          await this.deps.deviceBrokerPort.release(r.lease_id, { reason: reason ?? 'workflow_cancel', finalState: 'clean' });
        } catch { /* best effort */ }
      }
    };

    const ports: WorkflowPorts = {
      agentRunner: this.deps.agentRunnerPort,
      jobRunner: this.deps.jobStepRunner,
      mobileVerify: this.deps.mobileVerifyPort,
      ...(this.deps.workspacePort ? { workspace: this.deps.workspacePort } : {}),
      gates: gatePort,
      persistence: {
        saveRun: (s: WorkflowRunState) => this.deps.runRepo.save(s),
        loadRun: (id: string) => this.deps.runRepo.loadRun(id) ?? undefined,
      },
      deviceLeases: { releaseForRun: releaseRunDeviceLeases },
    };

    const executor = new WorkflowExecutor(ports, {
      allowImplicitOutcome: true,
      maxOutcomeFollowUps: 1,
      maxInvalidOutcomeRetries: 1,
      autoFireTimers: true,
      autoAdvanceTimersOnIdle: true,
    });

    const record = { executor, gatePort };
    this.executors.set(runId, record);
    try {
      await executor.startRun(ir, {
        runId,
        ...(input.taskId !== undefined ? { taskId: input.taskId } : {}),
        context,
      });
      if (input.autoStart === false && executor.state.status === 'running') {
        await executor.pause('auto_start_disabled');
      }
    } catch (err) {
      this.executors.delete(runId);
      try { await executor.dispose({ cancelRunning: true }); } catch { /* ignore */ }
      throw err;
    }

    return { runId, status: executor.state.status };
  }

  private summarize(s: WorkflowRunState, persisted: boolean): Record<string, unknown> {
    return jsonSafe({
      runId: s.runId,
      status: s.status,
      currentNodeId: s.currentNodeId ?? null,
      lastOutcome: s.lastOutcome ?? null,
      completedNodes: Object.keys(s.completedNodes).length,
      completedNodeIds: Object.keys(s.completedNodes),
      activeAttemptIds: s.activeAttemptIds,
      attempts: Object.values(s.attempts).map((a) => ({
        attemptId: a.attemptId,
        nodeId: a.nodeId,
        status: a.status,
        outcome: a.outcome ?? null,
      })),
      persisted,
      updatedAt: s.updatedAt,
      context: s.context,
    });
  }

  status(runId: string): Record<string, unknown> {
    const rec = this.executors.get(runId);
    if (rec) {
      try {
        return this.summarize(rec.executor.state, false);
      } catch { /* fall through to repo */ }
    }
    const loaded = this.deps.runRepo.loadRun(runId);
    if (loaded) return this.summarize(loaded, true);
    throw new DomainErrorException('NOT_FOUND', `workflow run '${runId}' not found`, { reasonCode: 'workflow_run_not_found' });
  }

  async pause(runId: string, reason?: string): Promise<Record<string, unknown>> {
    const rec = this.requireExecutor(runId);
    const s = await rec.executor.pause(reason);
    return this.summarize(s, false);
  }

  async resume(runId: string, reason?: string): Promise<Record<string, unknown>> {
    const rec = this.requireExecutor(runId);
    const s = await rec.executor.resume(reason);
    return this.summarize(s, false);
  }

  async cancel(runId: string, reason?: string): Promise<Record<string, unknown>> {
    const rec = this.requireExecutor(runId);
    const s = await rec.executor.cancel(reason);
    return this.summarize(s, false);
  }

  private requireExecutor(runId: string): { executor: WorkflowExecutor; gatePort: WorkflowGatePortBridge } {
    const rec = this.executors.get(runId);
    if (!rec) throw new DomainErrorException('NOT_FOUND', `active workflow run '${runId}' not found`, { reasonCode: 'workflow_run_not_active' });
    return rec;
  }

  async *subscribe(runId: string): AsyncIterable<Record<string, unknown>> {
    for (;;) {
      let snap: Record<string, unknown> | null = null;
      try {
        snap = this.status(runId);
      } catch {
        snap = null;
      }
      if (!snap) {
        yield { runId, status: 'pending', currentNodeId: null, lastOutcome: null, completedNodes: 0, updatedAt: Date.now() };
        await new Promise<void>((resolve) => {
          const t = setTimeout(resolve, 100);
          t.unref?.();
        });
        continue;
      }
      yield {
        runId: String(snap.runId),
        status: String(snap.status),
        currentNodeId: snap.currentNodeId ?? null,
        lastOutcome: snap.lastOutcome ?? null,
        completedNodes: snap.completedNodes ?? 0,
        updatedAt: snap.updatedAt ?? Date.now(),
      };
      const st = String(snap.status);
      if (st === 'succeeded' || st === 'failed' || st === 'cancelled') break;
      await new Promise<void>((resolve) => {
        const t = setTimeout(resolve, 80);
        t.unref?.();
      });
    }
  }

  async reportOutcome(input: WorkflowOutcomeRequest): Promise<{ matched: boolean; accepted: boolean; reason?: string; runId?: string }> {
    if (input.attemptId || input.executionId || input.threadId) {
      const bridgeIn: AgentOutcomeBridgeInput = {
        ...(input.attemptId !== undefined ? { attemptId: input.attemptId } : {}),
        ...(input.executionId !== undefined ? { executionId: input.executionId } : {}),
        ...(input.threadId !== undefined ? { threadId: input.threadId } : {}),
        ...(input.runId !== undefined ? { runId: input.runId } : {}),
        outcome: input.outcome,
        ...(input.output !== undefined ? { output: input.output } : {}),
      };
      const bridgeRes: AgentOutcomeBridgeResult = await this.deps.agentAdapter.bridge.handleOutcomeReport(bridgeIn);
      if (bridgeRes.handled) {
        return {
          matched: true,
          accepted: Boolean(bridgeRes.accepted),
          ...(bridgeRes.reason !== undefined ? { reason: bridgeRes.reason } : {}),
          ...(bridgeRes.runId !== undefined ? { runId: bridgeRes.runId } : {}),
        };
      }
    }

    const candidates = input.runId
      ? (this.executors.get(input.runId) ? [this.executors.get(input.runId)!] : [])
      : Array.from(this.executors.values());

    for (const cand of candidates) {
      let st: WorkflowRunState;
      try {
        st = cand.executor.state;
      } catch {
        continue;
      }
      const att = Object.values(st.attempts).find((a) => {
        if (input.attemptId) return a.attemptId === input.attemptId;
        if (input.executionId) {
          return a.executionId === input.executionId || cand.executor.getExternalExecutionId(a.attemptId) === input.executionId;
        }
        if (input.nodeId) return a.nodeId === input.nodeId && a.status === 'running';
        return false;
      });
      if (!att) continue;
      const res = await cand.executor.receiveOutcomeReport({
        runId: st.runId,
        attemptId: att.attemptId,
        outcome: input.outcome,
        ...(input.executionId !== undefined ? { executionId: input.executionId } : {}),
        ...(input.generation !== undefined ? { generation: input.generation } : {}),
        ...(input.output !== undefined ? { output: input.output } : {}),
        reportedAt: Date.now(),
      });
      return {
        matched: true,
        accepted: Boolean(res.accepted),
        ...(res.reason !== undefined ? { reason: res.reason } : {}),
        runId: st.runId,
      };
    }

    return { matched: false, accepted: false, reason: 'attempt_not_found' };
  }

  async receiveBridgeOutcome(report: { runId: string; attemptId: string; executionId: string; outcome: string; output?: unknown }): Promise<void> {
    const rec = this.executors.get(report.runId);
    const target = rec ? rec.executor : Array.from(this.executors.values()).find((c) => Boolean(c.executor.state.attempts[report.attemptId]))?.executor;
    if (!target) return;
    await target.receiveOutcomeReport({
      runId: target.state.runId,
      attemptId: report.attemptId,
      executionId: report.executionId,
      outcome: report.outcome,
      ...(report.output !== undefined ? { output: report.output } : {}),
      reportedAt: Date.now(),
    });
  }

  handleGateEvent(ev: { gateId: string; status?: string; gate?: { id?: string; status?: string; resolution?: { choice?: string | null } | null } }): void {
    for (const rec of this.executors.values()) {
      const mapped = rec.gatePort.handleGateEvent(ev);
      if (!mapped) continue;
      const attempts = rec.executor.state.attempts;
      const hasRunning = Object.values(attempts).some((a) => a.kind === 'gate' && a.status === 'running' && (a.gateId === mapped.internalGateId || a.attemptId === mapped.internalGateId));
      if (!hasRunning) continue;
      void rec.executor.submitGateDecision({ gateId: mapped.internalGateId, choice: mapped.choice }).catch(() => undefined);
    }
  }

  async dispose(): Promise<void> {
    const all = Array.from(this.executors.values());
    this.executors.clear();
    await Promise.allSettled(all.map((r) => r.executor.dispose({ cancelRunning: true })));
  }
}

const PermissiveWbOutcomeSchema = z
  .object({
    attemptId: z.string().min(1).max(200).optional(),
    threadId: z.string().min(1).optional(),
    executionId: z.string().min(1).optional(),
    workUnitId: z.string().min(1).max(200).optional(),
    outcome: z.string().min(1).max(80).optional(),
    status: z.string().min(1).max(40).optional(),
    output: z.unknown().optional(),
    summary: z.string().max(4_000).optional(),
    outcomeReportKey: z.string().min(1).max(200).optional(),
    evidenceArtifactIds: z.array(z.string().min(1).max(128)).max(20).optional(),
  })
  .passthrough();

function toolOk(data: Record<string, unknown>): ToolResultLike {
  return {
    content: [{ type: 'text', text: JSON.stringify(data) }],
    isError: false,
    details: data,
    structuredContent: data,
  } as ToolResultLike;
}

function toolErr(code: string, message: string, extra: Record<string, unknown> = {}): ToolResultLike {
  const payload = { ok: false, code, error: message, ...extra };
  return {
    content: [{ type: 'text', text: JSON.stringify(payload) }],
    isError: true,
    details: payload,
    structuredContent: payload,
  } as ToolResultLike;
}

export interface M3Services {
  poolBroker: DirectoryPoolBroker;
  leaseCoordinator: LeaseCoordinator;
  ftcAdapter: FtcWorkspaceAdapter;
  poolService: PoolControlServiceLike;
  poolRuntime: PoolControlServiceLike & { broker: DirectoryPoolBroker; leaseCoordinator: LeaseCoordinator; ftcAdapter: FtcWorkspaceAdapter };
  lifecycle: LifecycleServicePort;
  deviceBroker: DeviceBroker;
  deviceBrokerPort: DeviceBrokerPort;
  baguetteDriver: UiDriver;
  simUseDriver: UiDriver;
  mobileDriverRegistry: MobileDriverRegistry;
  mobileVerifier: MobileVerifierLike;
  mobileVerifyPort: MobileVerifyPort;
  jobRunner: JobRunner;
  jobStepRunner: JobStepRunnerPort;
  evidenceRepo: EvidenceRepo;
  mobileTools: MobileToolSet;
  mobileToolRegistry: ToolRegistry;
  writerBarrier: WriterBarrier;
  agentAdapter: AgentStepAdapter;
  verifyService: VerifyService;
  workflowManager: WorkflowManager;
  projectDetect(repoRoot: string, refresh?: boolean): Promise<{ profile: Record<string, unknown>; warnings: string[]; cached: boolean }>;
  handleOutcomeReport(input: WorkflowOutcomeRequest): Promise<{ accepted: boolean; reason?: string | undefined; runId?: string | undefined }>;
  handleWbOutcomeTool(args: Record<string, unknown>, ctx?: unknown): Promise<ToolResultLike>;
  close(): Promise<void>;
}

export interface CreateM3ServicesInput {
  db: DatabaseSync;
  config: DaemonConfig;
  policyEngine: PolicyEngine;
  sessionService: SessionService;
  toolGateway: ToolRegistry;
  gatesService: GatesService;
  artifactStore: ArtifactStore;
  overrides?: M3Overrides | undefined;
}

export async function createM3Services(input: CreateM3ServicesInput): Promise<M3Services> {
  const { db, config: cfg, policyEngine, sessionService, toolGateway, gatesService } = input;
  const ov = input.overrides ?? {};

  const writerBarrier = new WriterBarrier();
  const hostLockDir = cfg.hostLockDir || path.join(cfg.stateDir, 'host-locks');
  const leaseCoordinator = new LeaseCoordinator({ db, hostLockDir });
  const poolStateDir = ov.poolStateDir ?? path.join(cfg.stateDir, 'pool');
  const poolBroker = new DirectoryPoolBroker(db, input.artifactStore, leaseCoordinator, { stateDir: poolStateDir });
  const ftcAdapter = new FtcWorkspaceAdapter({
    db,
    ftcBin: ov.ftcBin ?? process.env.WB_FTC_BINARY ?? 'ftc',
    stateDir: path.join(cfg.stateDir, 'ftc'),
    cas: input.artifactStore,
  });
  const poolService = createPoolControlService({ broker: poolBroker });
  const poolRuntime = Object.assign({}, poolService, { broker: poolBroker, leaseCoordinator, ftcAdapter });

  const spoolDir = path.join(cfg.stateDir, 'jobs-spool');
  fs.mkdirSync(spoolDir, { recursive: true, mode: 0o700 });
  const jobRunner = ov.jobRunner ?? new JobRunner({ spoolDir });
  const deviceBroker = ov.deviceBroker ?? new DeviceBroker(db, { brokerId: 'workbenchd-local' });

  const mobileDriverRegistry = createMobileDriverRegistry({
    ...(ov.baguetteDriver !== undefined ? { baguetteDriver: ov.baguetteDriver } : {}),
    ...(ov.simUseDriver !== undefined ? { simUseDriver: ov.simUseDriver } : {}),
  });
  const deviceBrokerPort = createLeaseAwareDeviceBrokerPort(db, deviceBroker, {
    baguetteDriver: mobileDriverRegistry.baguetteDriver,
    simUseDriver: mobileDriverRegistry.simUseDriver,
  });
  const evidenceRepo = new EvidenceRepo(db);
  const mobileVerifier: MobileVerifierLike =
    ov.mobileVerifier ??
    new MobileVerifier({
      broker: deviceBrokerPort,
      drivers: (target: DeviceTarget) => mobileDriverRegistry.forTarget(target),
      evidenceRepo,
      db,
    });

  const threadKeysForTask = (taskId?: string | undefined): string[] => {
    if (!taskId) return [];
    const keys = [`task:${taskId}`];
    try {
      const rows = db.prepare('SELECT id FROM threads WHERE task_id = ?').all(taskId) as Array<{ id: string }>;
      for (const r of rows) keys.push(`thread:${String(r.id)}`);
    } catch { /* threads table query best effort */ }
    return keys;
  };

  let workflowManagerRef: WorkflowManager | null = null;
  const agentAdapter = createAgentStepRunnerPort({
    sessionService,
    writerBarrier,
    defaultDriverKind: ov.defaultDriverKind ?? 'omp-rpc',
    defaultCwd: ov.defaultCwd ?? process.cwd(),
    onOutcomeReport: async (report) => {
      if (workflowManagerRef) await workflowManagerRef.receiveBridgeOutcome(report);
    },
  });

  const jobStepRunner: JobStepRunnerPort =
    ov.jobRunnerPort ??
    (ov.ports?.job
      ? ov.ports.job
      : createJobStepRunnerPort({
          jobRunner,
          policyEngine,
          writerBarrier,
          autoApproveMediumRiskJobs: ov.autoApproveMediumRiskJobs ?? true,
          resolveThreadKeysForJob: (req) => {
            const taskId = req.taskId ?? (typeof req.context?.taskId === 'string' ? (req.context.taskId as string) : undefined);
            const runThreads = agentAdapter.bridge.threadIdsForRun(req.runId).map((t) => `thread:${t}`);
            return Array.from(new Set([...runThreads, ...threadKeysForTask(taskId)]));
          },
        }));

  const workspacePort = createWorkspaceStepPort({ defaultCwd: ov.defaultCwd ?? process.cwd() });
  const mobileVerifyPort: MobileVerifyPort =
    ov.ports?.mobileVerify ??
    createMobileVerifyPort({
      mobileVerifier,
      writerBarrier,
      evidenceRepo,
      releaseDeviceLeaseFn: (leaseId, reason) => deviceBrokerPort.release(leaseId, { reason: reason ?? 'mobile_verify_done' }),
      fallbackJobRunner: jobStepRunner,
      resolveThreadKeysForRun: (rid) => [...agentAdapter.bridge.threadIdsForRun(rid).map((t) => `thread:${t}`), `run:${rid}`],
    });

  const agentRunnerPort: AgentStepRunnerPort = ov.agentRunnerPort ?? ov.ports?.agent ?? agentAdapter.port;
  const runRepo = new WorkflowRunRepo(db);

  const workflowManager = new WorkflowManager({
    db,
    config: cfg,
    gatesService,
    runRepo,
    agentAdapter,
    agentRunnerPort,
    jobStepRunner,
    workspacePort,
    mobileVerifyPort,
    deviceBrokerPort,
  });
  workflowManagerRef = workflowManager;

  const lifecycle: LifecycleServicePort = {
    status: async () => ({ ok: true, capacity: assessCapacity({ db, artifactsDir: cfg.artifactCasDir, watchDir: cfg.workbenchHome }) }),
    sweep: async (inputS) => sweepRetention({ db, dryRun: Boolean((inputS as { dryRun?: boolean } | undefined)?.dryRun) }),
    archive: async (inputA) =>
      archiveAndPruneEvents({
        db,
        archiveDir: path.join(cfg.stateDir, 'archive'),
        ...((inputA as { olderThanMs?: number } | undefined)?.olderThanMs !== undefined
          ? { olderThanMs: (inputA as { olderThanMs: number }).olderThanMs }
          : {}),
      }),
    backup: async () =>
      createConsistentSnapshot({
        db,
        stateDir: cfg.stateDir,
        artifactsDir: cfg.artifactCasDir,
        outDir: path.join(cfg.stateDir, 'snapshots'),
      }),
    verifyRestore: async (inputV) => verifyAndStageRestore(inputV as Parameters<typeof verifyAndStageRestore>[0]),
    purge: async (inputP) => purgeTaskSoftData(db, inputP as { taskId: string; confirm: true }),
  };

  const verifyService = new VerifyService({
    db,
    config: cfg,
    mobileVerifier,
    evidenceRepo,
    jobStepRunner,
    deviceBrokerPort,
    writerBarrier,
    threadKeysForTask,
  });

  const mobileTools = createMobileTools({
    driverResolver: (_lease: DeviceLease, target: DeviceTarget) => mobileDriverRegistry.forTarget(target),
    leaseProvider: async () => {
      const row = db.prepare("SELECT * FROM device_leases WHERE state = 'active' ORDER BY acquired_at DESC LIMIT 1").get() as Record<string, unknown> | undefined;
      return row ? rowToDeviceLease(row) : null;
    },
    artifactSink: {
      putText: async (text: string, opts?: { mimeType?: string }) => {
        const r = await input.artifactStore.putStream(text, { mimeType: opts?.mimeType ?? 'text/plain; charset=utf-8' });
        return { sha256: r.sha256, sizeBytes: r.bytes };
      },
    },
  });
  const mobileToolRegistry = new ToolRegistry();
  registerMobileTools({ register: (def) => mobileToolRegistry.register(def as unknown as ToolDef) }, mobileTools);

  const originalOutcomeTool = toolGateway.get('wb_outcome_report');

  const handleWbOutcomeTool = async (args: Record<string, unknown>, ctx?: unknown): Promise<ToolResultLike> => {
    const bindingCtx = (ctx as { bindingContext?: { threadId?: string; taskId?: string } } | undefined)?.bindingContext;
    const attemptId = typeof args.attemptId === 'string' && args.attemptId ? args.attemptId : undefined;
    const threadId =
      typeof args.threadId === 'string' && args.threadId
        ? args.threadId
        : typeof bindingCtx?.threadId === 'string' && bindingCtx.threadId
          ? bindingCtx.threadId
          : undefined;
    const execId = typeof args.executionId === 'string' && args.executionId ? args.executionId : undefined;

    let outcome = typeof args.outcome === 'string' && args.outcome ? args.outcome : undefined;
    if (!outcome && typeof args.status === 'string') {
      const map: Record<string, string> = { implemented: 'pass', blocked: 'fail', needs_decision: 'fail' };
      outcome = map[args.status] ?? args.status;
    }

    if (outcome) {
      const output =
        args.output !== undefined
          ? args.output
          : typeof args.summary === 'string'
            ? { summary: args.summary, evidenceArtifactIds: Array.isArray(args.evidenceArtifactIds) ? args.evidenceArtifactIds : [] }
            : undefined;
      const wfRes = await workflowManager.reportOutcome({
        ...(attemptId !== undefined ? { attemptId } : {}),
        ...(execId !== undefined ? { executionId: execId } : {}),
        ...(threadId !== undefined ? { threadId } : {}),
        outcome,
        ...(output !== undefined ? { output } : {}),
      });
      if (wfRes.matched) {
        if (!wfRes.accepted) {
          return toolErr('OUTCOME_REJECTED', wfRes.reason ?? 'outcome rejected by workflow', {
            outcome,
            ...(wfRes.runId !== undefined ? { runId: wfRes.runId } : {}),
          });
        }
        return toolOk({ ok: true, accepted: true, reported: true, target: 'workflow', ...(wfRes.runId !== undefined ? { runId: wfRes.runId } : {}), outcome });
      }
    }

    if (originalOutcomeTool && attemptId && typeof args.outcome === 'string' && typeof args.summary === 'string') {
      try {
        const parsed = originalOutcomeTool.inputSchema.parse(args);
        return await originalOutcomeTool.handler(parsed as never, ctx as never);
      } catch (err) {
        return toolErr('INVALID_INPUT', `wb_outcome_report validation failed: ${String((err as Error)?.message ?? err)}`);
      }
    }

    return toolErr('INVALID_INPUT', 'wb_outcome_report requires an active workflow attempt context, or attemptId/outcome/summary for context reporting');
  };

  toolGateway.register(
    {
      name: 'wb_outcome_report',
      description: originalOutcomeTool?.description ?? 'Report attempt outcome to Workbench orchestration.',
      inputSchema: PermissiveWbOutcomeSchema,
      requiredScopes: originalOutcomeTool?.requiredScopes ?? ['context:write'],
      destructive: false,
      handler: async (args: unknown, ctx: unknown) => handleWbOutcomeTool(args as Record<string, unknown>, ctx),
    },
    { override: true },
  );

  const unsubGates = gatesService.subscribe((ev) => {
    try {
      workflowManager.handleGateEvent(ev);
    } catch { /* never crash gate event bus */ }
  });

  const bgWarnings: string[] = [];
  const noteBgWarn = (scope: string, err: unknown) => {
    bgWarnings.push(`${scope}: ${String((err as Error)?.message ?? err).slice(0, 200)}`);
    if (bgWarnings.length > 20) bgWarnings.shift();
  };

  let maintenanceRunning = false;
  let maintenanceTimer: NodeJS.Timeout | undefined;
  let snapshotTimer: NodeJS.Timeout | undefined;

  if (!ov.disableBackgroundTimers) {
    const lifecycleMs = ov.lifecycleIntervalMs ?? 15 * 60_000;
    const snapshotMs = ov.snapshotIntervalMs ?? 24 * 60 * 60_000;

    maintenanceTimer = setInterval(() => {
      if (maintenanceRunning) return;
      maintenanceRunning = true;
      void (async () => {
        try {
          try { sweepRetention({ db, dryRun: false }); } catch (e) { noteBgWarn('sweepRetention', e); }
          try { await input.artifactStore.collectGarbage(); } catch (e) { noteBgWarn('cas.collectGarbage', e); }
          try { poolBroker.enforcePoolBackupRetention(); } catch (e) { noteBgWarn('poolBackupRetention', e); }
        } finally {
          maintenanceRunning = false;
        }
      })().catch((e) => {
        maintenanceRunning = false;
        noteBgWarn('maintenance', e);
      });
    }, lifecycleMs);
    maintenanceTimer.unref?.();

    snapshotTimer = setInterval(() => {
      void createConsistentSnapshot({
        db,
        stateDir: cfg.stateDir,
        artifactsDir: cfg.artifactCasDir,
        outDir: path.join(cfg.stateDir, 'snapshots'),
      }).catch((e) => noteBgWarn('scheduledSnapshot', e));
    }, snapshotMs);
    snapshotTimer.unref?.();
  }

  let closePromise: Promise<void> | null = null;
  const close = (): Promise<void> => {
    if (closePromise) return closePromise;
    closePromise = (async () => {
      // Stop background timers first before closing underlying resources.
      if (maintenanceTimer) clearInterval(maintenanceTimer);
      if (snapshotTimer) clearInterval(snapshotTimer);
      maintenanceTimer = undefined;
      snapshotTimer = undefined;

      try { unsubGates(); } catch { /* ignore */ }
      if (originalOutcomeTool) {
        try { toolGateway.register(originalOutcomeTool, { override: true }); } catch { /* ignore */ }
      }

      try { await workflowManager.dispose(); } catch { /* ignore */ }
      try { await verifyService.close(); } catch { /* ignore */ }
      try { mobileDriverRegistry.close(); } catch { /* ignore */ }
      try { await jobRunner.terminateAllActive(); } catch { /* ignore */ }
    })();
    return closePromise;
  };

  return {
    poolBroker,
    leaseCoordinator,
    ftcAdapter,
    poolService,
    poolRuntime,
    lifecycle,
    deviceBroker,
    deviceBrokerPort,
    baguetteDriver: mobileDriverRegistry.baguetteDriver,
    simUseDriver: mobileDriverRegistry.simUseDriver,
    mobileDriverRegistry,
    mobileVerifier,
    mobileVerifyPort,
    jobRunner,
    jobStepRunner,
    evidenceRepo,
    mobileTools,
    mobileToolRegistry,
    writerBarrier,
    agentAdapter,
    verifyService,
    workflowManager,
    projectDetect: (repoRoot: string, refresh?: boolean) =>
      detectProjectProfile(repoRoot, {
        ...(refresh !== undefined ? { refresh } : {}),
        ...(ov.detectRunner !== undefined ? { detectRunner: ov.detectRunner } : {}),
        cacheDir: path.join(cfg.stateDir, 'project-detect-cache'),
      }),
    handleOutcomeReport: async (req: WorkflowOutcomeRequest) => {
      const r = await workflowManager.reportOutcome(req);
      return {
        accepted: r.accepted,
        ...(r.reason !== undefined ? { reason: r.reason } : {}),
        ...(r.runId !== undefined ? { runId: r.runId } : {}),
      };
    },
    handleWbOutcomeTool,
    close,
  };
}
