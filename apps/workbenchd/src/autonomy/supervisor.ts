import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import type { DomainEvent } from '@wb/contracts/events';
import { canWriteHumanProvenance, evaluateAcceptanceGate, type EvidenceKind, type VerificationEvidence } from '@wb/contracts/evidence';
import type { AcceptanceContract, AcceptanceCriterion } from '@wb/contracts/acceptance';
import type { TaskSpec } from '@wb/contracts/task';
import type { RuntimeEvent } from '@wb/contracts/runtime-event';
import type { RunRecord, TaskRecord } from '@wb/kernel/state';
import { detectStagnation, type RoundHistoryItem, type StagnationResult } from '@wb/kernel/budget';
import type { WorkbenchDb } from '@wb/storage/db';
import { runGit } from '@wb/workspace/git';
import { computeTreeHash } from '@wb/workspace/tree';
import { triageFailure, detectTestTampering, type FailureTriageVerdict } from '@wb/policy/engine';
import { digestText } from '@wb/native-bridge/log-digester-ts';
import type { DaemonConfig } from '../config.js';
import type { ManagedBinding } from '../runtime/local-session-host.js';
import { DomainErrorException } from '../router-loader.js';
import {
  AcceptanceRunner,
  resolveVerificationPlan,
  type CriterionRunResult,
  type VerificationPlan,
} from './acceptance-runner.js';
import {
  checkProtectedManifest,
  loadProtectedManifest,
  restoreProtectedManifest,
  type ProtectedManifest,
} from './protected-guard.js';
import type { OutcomeReport } from './host-tools.js';

export interface RunWorkspaceInfo {
  worktreePath: string;
  worktreeId?: string;
  repoRoot: string;
  baseSha?: string;
  isolated: boolean;
}

export interface CheckpointSummary {
  treeHash: string;
  checkpointCommitOid?: string;
  refName?: string;
  diffStat: string;
  worktreePath: string;
}

export interface SupervisorDeps {
  db: WorkbenchDb;
  cfg: DaemonConfig;
  logger: (level: 'info' | 'warn' | 'error', message: string) => void;
  getTaskSpec(taskId: string): TaskSpec | undefined;
  getRun(runId: string): RunRecord | undefined;
  getTask(taskId: string): TaskRecord | undefined;
  getProtectedPathsForTask(taskId: string): string[];
  getRunWorkspace(runId: string, taskId: string, binding: ManagedBinding): Promise<RunWorkspaceInfo>;
  submitKernel(cmd: { commandId?: string; type: string; payload: Record<string, unknown> }): void;
  persistEvent(
    type: DomainEvent['type'],
    payload: Record<string, unknown>,
    refs?: { taskId?: string; runId?: string; threadId?: string; treeHash?: string },
  ): void;
  computeCheckpoint(input: {
    runId: string;
    taskId: string;
    binding: ManagedBinding;
    extra?: Record<string, unknown>;
  }): Promise<CheckpointSummary>;
  submitPromptToRun(input: {
    runId: string;
    taskId: string;
    text: string;
    isRepair?: boolean;
  }): { logicalTurnKey?: string; dispatched: boolean; budgetExhausted?: boolean };
  hasQueuedPrompts(runId: string): boolean;
  flushQueuedPrompts(runId: string): void;
  waitForNextSettle(runId: string, timeoutMs: number): Promise<{ binding: ManagedBinding; event: RuntimeEvent }>;
  openManualGate(input: {
    taskId: string;
    runId: string;
    title: string;
    choices: string[];
    actionDigest?: string;
  }): Promise<{ gateId: string; choice: string | null }>;
  assertGateActionApproved(gateId: string, expectedActionObj: unknown): void;
  getRejectedHypotheses(taskId: string, limit: number): string[];
  consumeOutcomeReport(runId: string): OutcomeReport | undefined;
  clearTerminalRunCache?(runId: string): void;
}

interface RoundSnapshot {
  treeHash: string;
  commitOid?: string;
}

export interface SupervisorOptions {
  turnSettleTimeoutMs?: number;
}

function sha256Hex(text: string): string {
  return crypto.createHash('sha256').update(text, 'utf8').digest('hex');
}

function stableStringify(v: unknown): string {
  if (v === null || typeof v !== 'object') return JSON.stringify(v);
  if (Array.isArray(v)) return `[${v.map(stableStringify).join(',')}]`;
  const keys = Object.keys(v as Record<string, unknown>).sort();
  return `{${keys.map((k) => `${JSON.stringify(k)}:${stableStringify((v as Record<string, unknown>)[k])}`).join(',')}}`;
}

export function actionDigestOf(obj: unknown): string {
  return sha256Hex(stableStringify(obj));
}

function isInside(child: string, parent: string): boolean {
  const rel = path.relative(parent, child);
  return rel === '' || (!rel.startsWith('..') && !path.isAbsolute(rel));
}

export function buildRepairPrompt(input: {
  objective: string;
  repairRound: number;
  maxRepairRounds: number;
  unmet: Array<{ criterionId: string; reason: string }>;
  digestSummary: string;
  tailLines: string[];
  protectedPaths: string[];
  rejectedHypotheses: string[];
  stagnation: StagnationResult;
  rolledBack: boolean;
}): string {
  const lines: string[] = [
    `[Workbench Core 自动验收未通过 · 第 ${input.repairRound}/${input.maxRepairRounds} 次自修复]`,
    `原始目标：${input.objective.slice(0, 400)}`,
    `本轮失败检查项：${input.unmet.map((u) => `${u.criterionId}(${u.reason})`).join('; ').slice(0, 600) || 'acceptance criteria unmet'}`,
    `失败诊断摘要：${input.digestSummary.slice(0, 700)}`,
    '关键输出尾部：',
    ...input.tailLines.slice(-20).map((l) => `  ${l.slice(0, 200)}`),
  ];

  if (input.rolledBack) {
    lines.push('注意：检测到尝试振荡或退化，Core 已在你的当前 worktree 内回滚到历史最佳检查点，请在恢复后的代码基础上重新实现。');
  }
  if (input.stagnation.stagnated) {
    lines.push(`停滞警告（${input.stagnation.signals.join(', ')}）：前序尝试未有效推进，请更换根本不同的修复思路，不要重复刚才的局部改动。`);
  }
  if (input.rejectedHypotheses.length > 0) {
    lines.push('已尝试但未通过验收的方案（禁止原样重走）：');
    for (const h of input.rejectedHypotheses.slice(0, 5)) lines.push(`  - ${h.slice(0, 220)}`);
  }
  if (input.protectedPaths.length > 0) {
    lines.push(`受保护路径（严禁新增/修改/删除其中内容，严禁用 skip/only 绕过测试）：${input.protectedPaths.slice(0, 10).join(', ')}`);
  }
  lines.push('完成修改并自测后，请调用 wb_outcome_report 汇报结果并结束本轮。');

  let text = lines.join('\n');
  if (text.length > 4_200) text = text.slice(0, 4_200);
  return text;
}

export async function rollbackIsolatedWorktreeToCommit(
  cfg: DaemonConfig,
  ws: RunWorkspaceInfo,
  commitOid: string,
): Promise<{ ok: boolean; treeHash: string }> {
  if (!ws.isolated || !ws.worktreeId || !isInside(path.resolve(ws.worktreePath), path.resolve(cfg.worktreeStateDir))) {
    throw new DomainErrorException('POLICY_DENIED', 'refusing checkpoint rollback on non-isolated or out-of-stateDir workspace', {
      reasonCode: 'rollback_path_not_isolated',
    });
  }
  if (!/^[0-9a-f]{40}$/.test(commitOid)) {
    throw new DomainErrorException('INVALID_INPUT', 'invalid commit OID for checkpoint rollback');
  }
  const reset = await runGit(['reset', '--hard', commitOid], { cwd: ws.worktreePath, allowNonZero: true, timeoutMs: 30_000 });
  if (reset.exitCode !== 0) throw new Error(`git reset failed during rollback: ${reset.stderr.slice(0, 300)}`);
  await runGit(['clean', '-fd'], { cwd: ws.worktreePath, allowNonZero: true, timeoutMs: 30_000 });
  const treeHash = await computeTreeHash(ws.worktreePath);
  return { ok: true, treeHash };
}

export class AutonomySupervisor {
  private readonly deps: SupervisorDeps;
  private readonly runner: AcceptanceRunner;
  private readonly turnTimeoutMs: number;
  private readonly supervisingRuns = new Set<string>();
  private stopping = false;

  constructor(deps: SupervisorDeps, opts: SupervisorOptions = {}, runner?: AcceptanceRunner) {
    this.deps = deps;
    this.runner = runner ?? new AcceptanceRunner(deps.db, deps.cfg);
    this.turnTimeoutMs = opts.turnSettleTimeoutMs ?? 10 * 60_000;
  }

  get activeSupervisionCount(): number {
    return this.supervisingRuns.size;
  }

  get activeVerificationJobCount(): number {
    return this.runner.runningCount;
  }

  isSupervising(runId: string): boolean {
    return this.supervisingRuns.has(runId);
  }

  startSupervision(binding: ManagedBinding, runId: string, taskId: string): void {
    if (this.stopping || this.supervisingRuns.has(runId)) return;
    const run = this.deps.getRun(runId);
    if (!run || ['succeeded', 'failed', 'cancelled', 'budget_exhausted', 'stagnated', 'cancelling'].includes(run.status)) return;
    this.supervisingRuns.add(runId);
    void this.loop(runId, taskId, binding)
      .catch((err) => {
        if (!this.stopping) this.deps.logger('error', `autonomy supervisor loop failed for ${runId}: ${(err as Error).message}`);
      })
      .finally(() => {
        this.supervisingRuns.delete(runId);
      });
  }

  async stopAll(): Promise<void> {
    this.stopping = true;
    await this.runner.stopAll();
  }

  private maxRepairRoundsFor(spec: TaskSpec | undefined): number {
    const raw = spec?.metadata?.maxRepairRounds;
    if (typeof raw === 'number' && Number.isInteger(raw) && raw >= 0 && raw <= 20) return raw;
    return 2;
  }

  private async runPlanCommands(
    plan: VerificationPlan,
    ws: RunWorkspaceInfo,
    taskId: string,
    binding: ManagedBinding,
    treeHashBefore: string,
  ): Promise<CriterionRunResult[]> {
    return this.runner.runAll(
      plan.commands.map((item) => ({
        item,
        worktreePath: ws.worktreePath,
        ...(ws.baseSha !== undefined ? { baseSha: ws.baseSha } : {}),
        taskId,
        bindingId: binding.bindingId,
        treeHashBefore,
      })),
    );
  }

  private makeSyntheticContract(plan: VerificationPlan): AcceptanceContract {
    return {
      schemaVersion: 1,
      version: 1,
      criteria: plan.commands.map((c) => ({
        id: c.criterionId,
        kind: 'test' as const,
        text: c.label,
        required: c.required,
      })),
      protectedPaths: [],
    };
  }

  private async loop(runId: string, taskId: string, initialBinding: ManagedBinding): Promise<void> {
    let binding = initialBinding;
    const spec = this.deps.getTaskSpec(taskId);
    if (!spec) return;
    const protectedPaths = this.deps.getProtectedPathsForTask(taskId);
    const protectedManifest: ProtectedManifest | null = protectedPaths.length > 0
      ? loadProtectedManifest(this.deps.cfg.stateDir, taskId)
      : null;

    const history: RoundHistoryItem[] = [];
    const snapshots: RoundSnapshot[] = [];
    const maxRepairRounds = this.maxRepairRoundsFor(spec);
    let repairAttempts = 0;
    let infraRetries = 0;
    let round = 0;

    for (;;) {
      if (this.stopping) return;
      const runNow = this.deps.getRun(runId);
      if (!runNow || ['succeeded', 'failed', 'cancelled', 'budget_exhausted', 'stagnated', 'cancelling'].includes(runNow.status)) return;

      const ws = await this.deps.getRunWorkspace(runId, taskId, binding);
      if (!fs.existsSync(ws.worktreePath)) return;

      // 1. Consume agent outcome report (self-report is NEVER trusted as verification; cross-check against git).
      const outcome = this.deps.consumeOutcomeReport(runId);
      let outcomeCrossCheck: Record<string, unknown> | undefined;
      if (outcome) {
        outcomeCrossCheck = await this.crossCheckOutcomeReport(ws, outcome);
        if (outcome.status === 'blocked' || outcome.status === 'needs_decision') {
          this.deps.persistEvent('verification_completed', {
            taskId, runId, round, status: outcome.status === 'blocked' ? 'agent_blocked' : 'agent_needs_decision',
            treeHash: (await computeTreeHash(ws.worktreePath)),
            outcomeCrossCheck,
            summary: outcome.summary.slice(0, 1_000),
          }, { taskId, runId, threadId: binding.threadId });
          this.deps.submitKernel({ type: 'run.reconcileResult', payload: { runId, outcome: 'needs_human' } });
          return;
        }
      }

      // 2. Resolve verification plan (skip branch keeps M0 non-verifying tasks compatible).
      const plan = resolveVerificationPlan(ws.worktreePath, spec);
      if (plan.skip && (!spec.acceptanceContract || spec.acceptanceContract.criteria.length === 0)) {
        this.deps.persistEvent('verification_completed', {
          taskId, runId, round, status: 'skipped_no_oracle', treeHash: await computeTreeHash(ws.worktreePath),
        }, { taskId, runId, threadId: binding.threadId });
        const ckpt = await this.deps.computeCheckpoint({ runId, taskId, binding, extra: { verification: { status: 'skipped_no_oracle' } } });
        if (!this.isRunStillVerifiable(runId)) return;
        this.deps.submitKernel({
          commandId: `recon_skip_${runId}_${Date.now().toString(36)}`,
          type: 'run.reconcileResult',
          payload: { runId, outcome: 'completed', ...(ckpt.treeHash ? { treeHash: ckpt.treeHash } : {}) },
        });
        return;
      }

      // 3. Protected baseline hash check (unbypassable even if bash bypassed Policy R0).
      if (protectedManifest) {
        const protCheck = checkProtectedManifest(ws.worktreePath, protectedManifest);
        if (!protCheck.ok) {
          restoreProtectedManifest(ws.worktreePath, protectedManifest, protCheck);
          const violations = [...protCheck.changed, ...protCheck.added.map((a) => `+${a}`), ...protCheck.removed.map((r) => `-${r}`)];
          this.deps.persistEvent('verification_completed', {
            taskId, runId, round, status: 'anti_cheat_rejected', treeHash: await computeTreeHash(ws.worktreePath),
            antiCheatFindings: ['protected_paths_hash_mismatch'], protectedViolations: violations,
            ...(outcomeCrossCheck ? { outcomeCrossCheck } : {}),
          }, { taskId, runId, threadId: binding.threadId });
          this.deps.submitKernel({
            commandId: `ac_fail_${runId}_${round}`,
            type: 'effect_failed',
            payload: { runId, taskId, error: `protectedPaths modified (${violations.slice(0, 5).join(', ')}); baseline restored` },
          });
          this.deps.persistEvent('run_status_changed', { runId, taskId, status: 'paused', reason: 'anti_cheat_protected_path_violation' }, { taskId, runId });
          return;
        }
      }

      // 3b. Diff-level test bypass scan BEFORE executing verification commands (e.g. tampered package.json test script never runs).
      if (ws.baseSha) {
        try {
          const diffOut = await runGit(['diff', ws.baseSha], { cwd: ws.worktreePath, allowNonZero: true, timeoutMs: 20_000, maxOutputBytes: 4 * 1024 * 1024 });
          const tamper = detectTestTampering(diffOut.stdout);
          if (tamper.tampered) {
            this.deps.persistEvent('verification_completed', {
              taskId, runId, round, status: 'anti_cheat_rejected', treeHash: await computeTreeHash(ws.worktreePath),
              antiCheatFindings: tamper.findings, protectedViolations: [],
            }, { taskId, runId, threadId: binding.threadId });
            this.deps.submitKernel({
              commandId: `ac_diff_${runId}_${round}`,
              type: 'effect_failed',
              payload: { runId, taskId, error: `test-bypass tampering detected in diff (${tamper.findings.slice(0, 3).join(', ')})` },
            });
            this.deps.persistEvent('run_status_changed', { runId, taskId, status: 'paused', reason: 'anti_cheat_diff_tampering' }, { taskId, runId });
            return;
          }
        } catch (err) {
          this.deps.logger('warn', `diff tamper scan warning (non-fatal fallback to criteria execution): ${(err as Error).message}`);
        }
      }

      // 4. Mark task verifying & run Core JobRunner commands.
      this.deps.persistEvent('task_status_changed', { taskId, status: 'verifying', reason: 'core_acceptance_check' }, { taskId, runId });
      this.deps.persistEvent('verification_started', {
        taskId, runId, treeHash: await computeTreeHash(ws.worktreePath), criterionCount: plan.commands.length, round,
      }, { taskId, runId, threadId: binding.threadId });

      const results = await this.runPlanCommands(plan, ws, taskId, binding, await computeTreeHash(ws.worktreePath));
      if (this.stopping) return;
      if (!this.isRunStillVerifiable(runId)) return;

      const currentTreeHash = await computeTreeHash(ws.worktreePath);
      const evidence: VerificationEvidence[] = results.map((r) => {
        const verdict = AcceptanceRunner.evidenceVerdictForResult(r);
        return {
          id: `vev_${crypto.randomUUID().slice(0, 16)}`,
          taskId,
          criterionId: r.item.criterionId,
          kind: r.item.kind,
          verdict,
          treeHash: currentTreeHash,
          summary: `${r.item.argv.join(' ').slice(0, 120)} -> status=${r.job.status} exit=${r.job.exitCode ?? 'null'} (${r.job.durationMs}ms)\n${(r.job.tail.stderr || r.job.tail.stdout || '').slice(-1_200)}`.slice(0, 1_900),
          artifacts: [],
          provenance: { authorKind: 'workbench_policy', threadId: binding.threadId, bindingId: binding.bindingId, treeHash: currentTreeHash },
          createdAt: Date.now(),
        };
      });

      // Non-command manual criteria via actionDigest-bound human gate (only when required and commands didn't already fail? Evaluate all required for complete picture unless timed out).
      let manualTimedOut = false;
      for (const nc of plan.nonCommandCriteria) {
        if (!nc.required) continue;
        const criterion: AcceptanceCriterion = nc.criterion;
        const expectedObj = { criterionId: criterion.id, kind: criterion.kind, text: criterion.text, treeHash: currentTreeHash };
        const actionDigest = actionDigestOf(expectedObj);
        const gateRes = await this.deps.openManualGate({
          taskId,
          runId,
          title: `Acceptance check '${criterion.id}': ${criterion.text.slice(0, 120)}`,
          choices: ['Approve', 'Reject'],
          actionDigest,
        });
        if (this.stopping) return;
        let passed = false;
        let inconclusive = false;
        if (gateRes.choice === null) {
          manualTimedOut = true;
          inconclusive = true;
        } else if (gateRes.choice === 'Approve') {
          try {
            this.deps.assertGateActionApproved(gateRes.gateId, expectedObj);
            passed = canWriteHumanProvenance('local-control');
          } catch {
            passed = false;
          }
        }
        const kind: EvidenceKind = criterion.kind === 'review' ? 'review' : criterion.kind === 'screenshot' ? 'screenshot' : criterion.kind === 'ui_flow' ? 'ui_test' : 'manual';
        evidence.push({
          id: `vev_${crypto.randomUUID().slice(0, 16)}`,
          taskId,
          criterionId: criterion.id,
          kind,
          verdict: passed ? 'pass' : inconclusive ? 'inconclusive' : 'fail',
          treeHash: currentTreeHash,
          summary: gateRes.choice === null ? 'manual verification gate timed out' : `manual gate choice: ${gateRes.choice}`,
          artifacts: [],
          ...(passed
            ? { provenance: { authorKind: 'human_user', threadId: binding.threadId, treeHash: currentTreeHash } }
            : { provenance: { authorKind: 'system', threadId: binding.threadId, treeHash: currentTreeHash } }),
          createdAt: Date.now(),
        });
      }

      const effectiveContract = spec.acceptanceContract ?? this.makeSyntheticContract(plan);
      const gate = evaluateAcceptanceGate({ contract: effectiveContract, currentTreeHash, evidence, now: Date.now() });
      const passCount = evidence.filter((e) => e.verdict === 'pass').length;
      const failCount = evidence.filter((e) => e.verdict === 'fail').length;

      if (gate.verdict === 'pass') {
        this.deps.persistEvent('verification_completed', {
          taskId, runId, treeHash: currentTreeHash, round, status: 'passed', gateVerdict: 'pass',
          criteriaPassed: passCount, criteriaTotal: evidence.length,
          verificationStatus: 'passed',
          ...(outcomeCrossCheck ? { outcomeCrossCheck } : {}),
        }, { taskId, runId, threadId: binding.threadId, treeHash: currentTreeHash });

        if (this.deps.hasQueuedPrompts(runId)) {
          this.deps.flushQueuedPrompts(runId);
          this.deps.persistEvent('run_status_changed', { runId, status: 'running', reason: 'queued_user_followup' }, { taskId, runId });
          try {
            const next = await this.deps.waitForNextSettle(runId, this.turnTimeoutMs);
            binding = next.binding;
            continue;
          } catch {
            if (this.stopping) return;
            this.pauseRun(runId, taskId, 'followup_settle_timeout');
            return;
          }
        }

        const ckpt = await this.deps.computeCheckpoint({
          runId,
          taskId,
          binding,
          extra: { verification: { status: 'passed', round, criteriaPassed: passCount, criteriaTotal: evidence.length } },
        });
        if (!this.isRunStillVerifiable(runId)) return;
        this.deps.submitKernel({
          commandId: `recon_pass_${runId}_${round}_${Date.now().toString(36)}`,
          type: 'run.reconcileResult',
          payload: { runId, outcome: 'completed', ...(ckpt.treeHash ? { treeHash: ckpt.treeHash } : {}) },
        });
        return;
      }

      // Failure path: build digest & triage BEFORE writing verification_completed so event carries triage category.
      const failedRuns = results.filter((r) => AcceptanceRunner.evidenceVerdictForResult(r) !== 'pass');
      const combinedOut = failedRuns.map((r) => r.job.tail.stdout).join('\n').slice(-16_000);
      const combinedErr = failedRuns.map((r) => r.job.tail.stderr || r.job.tail.stderrHead).join('\n').slice(-16_000);
      const digest = digestText(`${combinedOut}\n${combinedErr}`);
      const triage = manualTimedOut
        ? { category: 'product_code', reasonCode: 'manual_verification_timeout', codeModificationAllowed: false, summary: 'Manual verification gate timed out' } as FailureTriageVerdict
        : triageFailure({
          exitCode: failedRuns[0]?.job.exitCode ?? null,
          signal: failedRuns[0]?.job.signal ?? null,
          timedOut: failedRuns.some((r) => r.job.timedOut),
          stdout: combinedOut,
          stderr: combinedErr,
          signatureHash: digest.signatureHash,
        });

      const statusLabel = triage.category === 'infra_env' ? 'infrastructure_error' : 'failed';
      this.deps.persistEvent('verification_completed', {
        taskId, runId, treeHash: currentTreeHash, round, status: statusLabel, gateVerdict: gate.verdict,
        failureSignature: digest.signatureHash,
        triageCategory: triage.category, triageReasonCode: triage.reasonCode,
        criteriaPassed: passCount, criteriaTotal: evidence.length,
        verificationStatus: statusLabel,
        unmet: gate.unmet.slice(0, 20),
        criteriaResults: evidence.map((e) => ({ criterionId: e.criterionId, verdict: e.verdict, summary: (e.summary ?? '').slice(0, 400) })),
        ...(outcomeCrossCheck ? { outcomeCrossCheck } : {}),
      }, { taskId, runId, threadId: binding.threadId, treeHash: currentTreeHash });

      if (manualTimedOut) {
        this.pauseRun(runId, taskId, 'manual_verification_gate_timeout');
        return;
      }

      // infra_env: NEVER ask model to change code; allow one free verification-only retry.
      if (triage.category === 'infra_env') {
        if (infraRetries < 1) {
          infraRetries += 1;
          continue;
        }
        this.deps.submitKernel({
          commandId: `eff_infra_${runId}_${Date.now().toString(36)}`,
          type: 'effect_failed',
          payload: { runId, taskId, error: `verification infrastructure failure: ${triage.summary} (${triage.reasonCode})` },
        });
        this.pauseRun(runId, taskId, triage.reasonCode);
        return;
      }

      // product_code: record rejected hypothesis & checkpoint attempt, check stagnation, then bounded repair or terminal fail.
      this.deps.submitKernel({
        commandId: `hyp_fail_${runId}_${round}_${repairAttempts}`,
        type: 'hypothesis.record',
        payload: {
          taskId,
          statement: `Round ${round + 1} fix attempt failed acceptance (${gate.unmet.map((u) => u.criterionId).join(', ') || 'criteria'}: ${digest.summary.slice(0, 160)})`,
          status: 'rejected',
          note: digest.summary.slice(0, 500),
          treeHash: currentTreeHash,
        },
      });

      const diffStat = (await runGit(['diff', '--shortstat', ws.baseSha ?? 'HEAD'], { cwd: ws.worktreePath, allowNonZero: true, timeoutMs: 10_000 })).stdout.trim();
      const diffLines = Number((diffStat.match(/(\d+) insertion/)?.[1] ?? 0)) + Number((diffStat.match(/(\d+) deletion/)?.[1] ?? 0));
      history.push({ round, treeHash: currentTreeHash, failureSignature: digest.signatureHash, passedCount: passCount, failedCount: failCount, diffLines });

      let rolledBack = false;
      try {
        const attemptCkpt = await this.deps.computeCheckpoint({
          runId, taskId, binding,
          extra: { attemptCheckpoint: true, round },
        });
        snapshots.push({
          treeHash: currentTreeHash,
          ...(attemptCkpt.checkpointCommitOid !== undefined ? { commitOid: attemptCkpt.checkpointCommitOid } : {}),
        });
      } catch {
        snapshots.push({ treeHash: currentTreeHash });
      }

      const stag = detectStagnation(history);
      if (stag.recommendedAction === 'rollback_best' && stag.bestRoundIndex >= 0 && snapshots[stag.bestRoundIndex]?.commitOid) {
        const target = snapshots[stag.bestRoundIndex]!;
        try {
          const rb = await rollbackIsolatedWorktreeToCommit(this.deps.cfg, ws, target.commitOid!);
          rolledBack = true;
          this.deps.persistEvent('checkpoint_restored', {
            taskId, runId, reason: 'stagnation_rollback_best', treeHash: rb.treeHash, checkpointTreeHash: rb.treeHash,
          }, { taskId, runId, threadId: binding.threadId, ...(rb.treeHash ? { treeHash: rb.treeHash } : {}) });
        } catch (err) {
          this.deps.logger('warn', `rollback skipped for ${runId}: ${(err as Error).message}`);
        }
      }

      repairAttempts += 1;
      round += 1;
      if (repairAttempts > maxRepairRounds) {
        this.deps.submitKernel({
          commandId: `recon_fail_${runId}_${Date.now().toString(36)}`,
          type: 'run.reconcileResult',
          payload: { runId, outcome: 'failed', reason: `acceptance verification failed after ${maxRepairRounds} auto-repair rounds` },
        });
        return;
      }

      const rejected = this.deps.getRejectedHypotheses(taskId, 5);
      const repairPrompt = buildRepairPrompt({
        objective: spec.objective,
        repairRound: repairAttempts,
        maxRepairRounds,
        unmet: gate.unmet,
        digestSummary: digest.summary,
        tailLines: digest.tail.length > 0 ? digest.tail : `${combinedOut}\n${combinedErr}`.split('\n').filter(Boolean).slice(-20),
        protectedPaths,
        rejectedHypotheses: rejected,
        stagnation: stag,
        rolledBack,
      });

      this.deps.persistEvent('run_status_changed', { runId, status: 'running', reason: 'auto_repair_next_round' }, { taskId, runId });
      this.deps.clearTerminalRunCache?.(runId);
      const sent = this.deps.submitPromptToRun({ runId, taskId, text: repairPrompt, isRepair: true });
      if (!sent.dispatched) {
        if (!this.isRunStillVerifiable(runId)) return;
        this.pauseRun(runId, taskId, 'repair_prompt_not_dispatched');
        return;
      }

      try {
        const next = await this.deps.waitForNextSettle(runId, this.turnTimeoutMs);
        binding = next.binding;
      } catch {
        if (this.stopping) return;
        const after = this.deps.getRun(runId);
        if (after && !['succeeded', 'failed', 'cancelled', 'paused'].includes(after.status)) {
          this.pauseRun(runId, taskId, 'repair_turn_timeout_or_session_lost');
        }
        return;
      }
    }
  }

  private isRunStillVerifiable(runId: string): boolean {
    const run = this.deps.getRun(runId);
    return Boolean(run && !['succeeded', 'failed', 'cancelled', 'budget_exhausted', 'stagnated', 'cancelling'].includes(run.status));
  }

  private pauseRun(runId: string, taskId: string, reason: string): void {
    this.deps.persistEvent('run_status_changed', { runId, taskId, status: 'paused', reason }, { taskId, runId });
  }

  private async crossCheckOutcomeReport(ws: RunWorkspaceInfo, report: OutcomeReport): Promise<Record<string, unknown>> {
    try {
      const baseRef = ws.baseSha ?? 'HEAD';
      const diff = await runGit(['diff', '--name-only', baseRef], { cwd: ws.worktreePath, allowNonZero: true, timeoutMs: 15_000 });
      const status = await runGit(['status', '--porcelain'], { cwd: ws.worktreePath, allowNonZero: true, timeoutMs: 15_000 });
      const actual = new Set<string>();
      for (const l of diff.stdout.split('\n')) if (l.trim()) actual.add(l.trim());
      for (const l of status.stdout.split('\n')) {
        if (!l.trim()) continue;
        const p = l.slice(3).trim().replace(/^"|"$/g, '');
        if (p) actual.add(p);
      }
      const claimed = new Set(report.claimedChangedFiles.map((f) => f.replace(/^\.\//, '')));
      const unreported = [...actual].filter((f) => !claimed.has(f)).slice(0, 30);
      const claimedButMissing = [...claimed].filter((f) => !actual.has(f)).slice(0, 30);
      return {
        agentStatus: report.status,
        matches: unreported.length === 0 && claimedButMissing.length === 0 && report.claimedChangedFiles.length > 0,
        unreportedActualChanges: unreported,
        claimedButNotChanged: claimedButMissing,
        assumptionsCount: report.assumptionsMade.length,
        claimedTestRuns: report.testsAgentClaimsToHaveRun.length,
      };
    } catch {
      return { agentStatus: report.status, crossCheckFailed: true };
    }
  }
}

