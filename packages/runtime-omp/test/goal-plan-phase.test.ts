import { describe, it, expect, afterEach } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {
  runOmpGoalPhase,
  isOmpNativeGoalEnabled,
  shouldUseOmpGoalPhaseForNode,
  OmpGoalPhaseError,
  OMP_NATIVE_GOAL_ENV_FLAG,
} from '../src/goal-phase.js';
import { runOmpPlanThenApprove } from '../src/plan-phase.js';

const tmpDirs: string[] = [];
const timers: ReturnType<typeof setTimeout>[] = [];

function makeTmpDir(): string {
  const d = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'wb-omp-goalplan-')));
  expect(d.startsWith(fs.realpathSync(os.tmpdir()) + path.sep)).toBe(true);
  expect(path.basename(d).startsWith('wb-omp-goalplan-')).toBe(true);
  tmpDirs.push(d);
  return d;
}

afterEach(() => {
  while (timers.length > 0) clearTimeout(timers.pop()!);
  while (tmpDirs.length > 0) {
    const d = tmpDirs.pop()!;
    const real = fs.realpathSync(d);
    expect(path.basename(real).startsWith('wb-omp-goalplan-')).toBe(true);
    fs.rmSync(real, { recursive: true, force: true });
  }
});

interface GoalFakeHandle {
  commands: Array<Record<string, unknown>>;
  planModeEnabled: boolean;
  vibeModeEnabled: boolean;
  goalPaused: boolean;
  turnRunning: boolean;
  continuationActive: boolean;
  listeners: Set<(frame: Record<string, unknown>) => void>;
  goalStatus: string;
  allowPlanExit: boolean;
  emit(frame: Record<string, unknown>): void;
  onFrame(fn: (frame: Record<string, unknown>) => void): () => void;
  rawCommand(cmd: Record<string, unknown>): Promise<Record<string, unknown>>;
}

function makeGoalFake(initial: Partial<GoalFakeHandle> = {}): GoalFakeHandle {
  const state: GoalFakeHandle = {
    commands: [],
    planModeEnabled: false,
    vibeModeEnabled: false,
    goalPaused: false,
    turnRunning: false,
    continuationActive: false,
    listeners: new Set(),
    goalStatus: '',
    allowPlanExit: true,
    emit(frame) {
      for (const fn of Array.from(state.listeners)) fn(frame);
    },
    onFrame(fn) {
      state.listeners.add(fn);
      return () => state.listeners.delete(fn);
    },
    async rawCommand(cmd) {
      state.commands.push(cmd);
      if (cmd.type === 'get_state') {
        return {
          success: true,
          data: {
            planModeEnabled: state.planModeEnabled,
            isStreaming: state.turnRunning,
            isSettled: !state.turnRunning,
            goal: state.goalStatus ? { goal: { objective: 'x', status: state.goalStatus }, enabled: state.goalStatus === 'active' } : null,
          },
        };
      }
      if (cmd.type === 'set_plan_mode') {
        if (cmd.enabled === false && !state.allowPlanExit) return { success: false, error: 'cannot exit plan' };
        state.planModeEnabled = cmd.enabled === true;
        return { success: true, data: { enabled: state.planModeEnabled } };
      }
      if (cmd.type === 'prompt' && typeof cmd.message === 'string') {
        if (cmd.message === '/plan off') {
          if (!state.allowPlanExit) return { success: false, error: 'blocked' };
          state.planModeEnabled = false;
          return { success: true, data: {} };
        }
        if (cmd.message === '/vibe off') {
          state.vibeModeEnabled = false;
          return { success: true, data: {} };
        }
      }
      if (cmd.type === 'goal') {
        if (cmd.op === 'create') {
          if (state.planModeEnabled) return { success: false, error: 'Exit plan mode before starting a goal.' };
          state.goalPaused = false;
          state.turnRunning = true;
          state.continuationActive = true;
          state.goalStatus = 'active';
          return { success: true, data: { goal: { objective: cmd.objective, status: 'active' } } };
        }
        if (cmd.op === 'pause') {
          state.goalPaused = true;
          state.goalStatus = 'paused';
          state.continuationActive = false;
          return { success: true, data: { goal: { status: 'paused' } } };
        }
        if (cmd.op === 'get') {
          return { success: true, data: { goal: { objective: 'obj', status: state.goalStatus } } };
        }
        if (cmd.op === 'drop') {
          state.goalStatus = 'dropped';
          state.continuationActive = false;
          return { success: true, data: {} };
        }
      }
      if (cmd.type === 'abort') {
        state.turnRunning = false;
        const t = setTimeout(() => {
          state.emit({ type: 'session_settled' });
        }, 2);
        timers.push(t);
        return { success: true, data: {} };
      }
      return { success: false, error: `unknown command ${String(cmd.type)}` };
    },
  };
  return Object.assign(state, initial);
}

describe('runOmpGoalPhase', () => {
  it('sends goal create with token_budget, maps complete goal to completed and cleans listeners', async () => {
    const fake = makeGoalFake();
    const origRaw = fake.rawCommand;
    fake.rawCommand = async (cmd) => {
      const r = await origRaw(cmd);
      if (cmd.type === 'goal' && cmd.op === 'create' && r.success) {
        queueMicrotask(() => {
          fake.emit({ type: 'goal_updated', goal: { objective: cmd.objective, status: 'complete' }, state: { goal: { status: 'complete' } } });
          fake.emit({ type: 'session_settled' });
        });
      }
      return r;
    };

    const res = await runOmpGoalPhase(fake, { objective: '  Ship feature  ', tokenBudget: 50_000, maxWallMs: 5_000 });
    expect(res.candidateStatus).toBe('completed');
    expect(res.objective).toBe('Ship feature');
    const createCmd = fake.commands.find((c) => c.type === 'goal' && c.op === 'create');
    expect(createCmd).toEqual({ type: 'goal', op: 'create', objective: 'Ship feature', token_budget: 50_000 });
    expect(fake.listeners.size).toBe(0);
  });

  it('never maps budget-limited goal status to completed (via goal_updated and via goal get after session_settled)', async () => {
    // Variant 1: goal_updated reports budget-limited.
    const f1 = makeGoalFake();
    const orig1 = f1.rawCommand;
    f1.rawCommand = async (cmd) => {
      const r = await orig1(cmd);
      if (cmd.type === 'goal' && cmd.op === 'create' && r.success) {
        queueMicrotask(() => {
          f1.goalStatus = 'budget-limited';
          f1.emit({ type: 'goal_updated', goal: { objective: 'obj', status: 'budget-limited' } });
          f1.emit({ type: 'session_settled' });
        });
      }
      return r;
    };
    const r1 = await runOmpGoalPhase(f1, { objective: 'obj', tokenBudget: 1000, maxWallMs: 5_000 });
    expect(r1.candidateStatus).not.toBe('completed');
    expect(r1.candidateStatus).toBe('budget_limited');

    // Variant 2: no goal_updated event for budget limit, only session_settled then goal get reveals budget-limited.
    const f2 = makeGoalFake();
    const orig2 = f2.rawCommand;
    f2.rawCommand = async (cmd) => {
      const r = await orig2(cmd);
      if (cmd.type === 'goal' && cmd.op === 'create' && r.success) {
        queueMicrotask(() => {
          f2.goalStatus = 'budget-limited';
          f2.turnRunning = false;
          f2.emit({ type: 'session_settled' });
        });
      }
      return r;
    };
    const r2 = await runOmpGoalPhase(f2, { objective: 'obj', tokenBudget: 1000, maxWallMs: 5_000, settleGraceMs: 15 });
    expect(r2.candidateStatus).not.toBe('completed');
    expect(r2.candidateStatus).toBe('budget_limited');
    expect(f2.commands.some((c) => c.type === 'goal' && c.op === 'get')).toBe(true);
  });

  it('on external abort sends goal pause before abort and waits for session_settled without residual continuation', async () => {
    const fake = makeGoalFake();
    const ac = new AbortController();
    const t = setTimeout(() => ac.abort('user_stop'), 25);
    timers.push(t);

    const res = await runOmpGoalPhase(fake, {
      objective: 'Long running autonomous goal',
      tokenBudget: 200_000,
      maxWallMs: 30_000,
      signal: ac.signal,
      abortSettleTimeoutMs: 1_000,
    });

    expect(res.candidateStatus).toBe('cancelled');
    expect(res.settled).toBe(true);
    const pauseIdx = fake.commands.findIndex((c) => c.type === 'goal' && c.op === 'pause');
    const abortIdx = fake.commands.findIndex((c) => c.type === 'abort');
    expect(pauseIdx).toBeGreaterThan(-1);
    expect(abortIdx).toBeGreaterThan(pauseIdx);
    expect(fake.goalPaused).toBe(true);
    expect(fake.turnRunning).toBe(false);
    expect(fake.continuationActive).toBe(false);
    expect(fake.listeners.size).toBe(0);
  });

  it('refuses to coexist with plan/vibe mode: normal exit first or explicit error without goal create', async () => {
    // Case 1: already in plan mode -> exits plan normally before create.
    const f1 = makeGoalFake({ planModeEnabled: true });
    let planActiveAtCreate = true;
    const orig1 = f1.rawCommand;
    f1.rawCommand = async (cmd) => {
      if (cmd.type === 'goal' && cmd.op === 'create') planActiveAtCreate = f1.planModeEnabled;
      const r = await orig1(cmd);
      if (cmd.type === 'goal' && cmd.op === 'create' && r.success) {
        queueMicrotask(() => f1.emit({ type: 'goal_updated', goal: { status: 'complete' } }));
      }
      return r;
    };
    const r1 = await runOmpGoalPhase(f1, { objective: 'goal after plan exit', maxWallMs: 5_000 });
    expect(r1.candidateStatus).toBe('completed');
    expect(planActiveAtCreate).toBe(false);

    // Case 2: plan mode cannot exit + onModeConflict='error' -> throws mode_conflict and never sends goal create.
    const f2 = makeGoalFake({ planModeEnabled: true, allowPlanExit: false });
    await expect(runOmpGoalPhase(f2, { objective: 'should not start', onModeConflict: 'error' })).rejects.toBeInstanceOf(OmpGoalPhaseError);
    expect(f2.commands.some((c) => c.type === 'goal' && c.op === 'create')).toBe(false);

    const f3 = makeGoalFake({ planModeEnabled: true, allowPlanExit: false });
    await expect(runOmpGoalPhase(f3, { objective: 'should not start' })).rejects.toMatchObject({ reasonCode: 'mode_conflict' });
    expect(f3.commands.some((c) => c.type === 'goal' && c.op === 'create')).toBe(false);
  });

  it('feature flag WB_OMP_NATIVE_GOAL is off by default and default workflow nodes do not select goal phase', async () => {
    expect(isOmpNativeGoalEnabled({})).toBe(false);
    expect(isOmpNativeGoalEnabled({ [OMP_NATIVE_GOAL_ENV_FLAG]: 'off_by_default' })).toBe(false);
    expect(isOmpNativeGoalEnabled({ [OMP_NATIVE_GOAL_ENV_FLAG]: '1' })).toBe(true);
    expect(shouldUseOmpGoalPhaseForNode({ kind: 'agent_task', role: 'writer' })).toBe(false);
    expect(shouldUseOmpGoalPhaseForNode({ kind: 'agent_task', goalPhase: true })).toBe(true);

    const fake = makeGoalFake();
    const res = await runOmpGoalPhase(fake, { objective: 'x', enforceFeatureFlag: true, env: {} });
    expect(res.candidateStatus).toBe('disabled');
    expect(fake.commands).toEqual([]);
  });
});

describe('runOmpPlanThenApprove', () => {
  it('enters plan mode, extracts full Markdown from PLAN.md artifact (beyond preview), approves native select and applies executionModel', async () => {
    const dir = makeTmpDir();
    const planFile = path.join(dir, 'PLAN.md');
    const bodyLines = Array.from({ length: 25 }, (_, i) => `Step ${i + 1}: implement module ${i + 1} and verify gate ${i + 1}`);
    const fullMarkdown = `# Implementation Plan\n\n${bodyLines.join('\n')}\n\nFULL_PLAN_TAIL_MARKER`;
    fs.writeFileSync(planFile, fullMarkdown, 'utf8');

    const events: string[] = [];
    const frames = new Set<(f: Record<string, unknown>) => void>();
    const state = { plan: false, isStreaming: false, configuredModels: [] as string[], responses: [] as Array<Record<string, unknown>> };

    const handle = {
      onFrame(fn: (f: Record<string, unknown>) => void) {
        frames.add(fn);
        return () => frames.delete(fn);
      },
      emit(f: Record<string, unknown>) {
        for (const fn of Array.from(frames)) fn(f);
      },
      async configure(patch: Record<string, unknown>) {
        if (typeof patch.model === 'string') {
          state.configuredModels.push(patch.model);
          events.push(`cfg:${patch.model}`);
        }
        return { model: patch.model as string | undefined, configOptions: {}, updatedAt: Date.now() };
      },
      async rawCommand(cmd: Record<string, unknown>) {
        if (cmd.type === 'get_state') {
          return { success: true, data: { planModeEnabled: state.plan, isStreaming: state.isStreaming, isSettled: !state.isStreaming, goal: null } };
        }
        if (cmd.type === 'set_plan_mode') {
          state.plan = cmd.enabled === true;
          if (!state.plan) events.push('plan_exit');
          return { success: true, data: { enabled: state.plan } };
        }
        if (cmd.type === 'prompt') {
          const msg = String(cmd.message);
          if (msg === '/plan on') {
            state.plan = true;
            return { success: true, data: {} };
          }
          if (msg === '/plan off') {
            state.plan = false;
            events.push('plan_exit');
            return { success: true, data: {} };
          }
          events.push(`prompt:${msg.slice(0, 20)}`);
          if (msg.includes('Plan the implementation')) {
            const t = setTimeout(() => {
              handle.emit({
                type: 'extension_ui_request',
                id: 'ui-plan-42',
                method: 'select',
                approval: true,
                title: 'Approve plan "Demo" and start implementation?\n\n# Short 12-line preview only',
                options: ['Approve and execute', 'Refine plan'],
                planFilePath: planFile,
              });
            }, 5);
            timers.push(t);
          }
          return { success: true, data: {} };
        }
        if (cmd.type === 'extension_ui_response') {
          state.responses.push(cmd);
          events.push('approve_response');
          if (cmd.value === 'Approve and execute') {
            state.plan = false; // RpcPlanController exits plan mode on approval.
            state.isStreaming = true; // Agent auto-continues from approved plan tool result.
          }
          return { success: true, data: {} };
        }
        return { success: false, error: `unknown ${String(cmd.type)}` };
      },
    };

    const res = await runOmpPlanThenApprove({
      handle,
      objective: 'Add dark mode toggle',
      planModel: 'prov/plan-model',
      executionModel: 'prov/exec-model',
      planTimeoutMs: 3_000,
    });

    expect(res.approved).toBe(true);
    expect(res.approvedViaDialog).toBe(true);
    expect(res.planModeExited).toBe(true);
    expect(res.planMarkdown).toContain('FULL_PLAN_TAIL_MARKER');
    expect(res.planMarkdown).toContain('Step 25');
    expect(res.artifactPath).toBe(planFile);
    expect(res.planArtifactPath).toBe(planFile);
    expect(state.responses).toEqual([{ type: 'extension_ui_response', id: 'ui-plan-42', value: 'Approve and execute' }]);

    expect(res.executionModel).toBe('prov/exec-model');
    expect(res.executionAutoContinued).toBe(true);
    expect(res.executionPromptSent).toBe(false);
    expect(state.configuredModels).toEqual(['prov/plan-model', 'prov/exec-model']);
    expect(events.indexOf('cfg:prov/plan-model')).toBeLessThan(events.indexOf('approve_response'));
    expect(events.indexOf('cfg:prov/exec-model')).toBeGreaterThan(events.indexOf('approve_response'));
    expect(frames.size).toBe(0);
  });

  it('extracts plan markdown from assistant message when no proposal dialog, exits plan mode and starts execution with executionModel', async () => {
    const frames = new Set<(f: Record<string, unknown>) => void>();
    const events: string[] = [];
    const state = { plan: false, isStreaming: false, execPrompts: [] as string[] };

    const handle = {
      onFrame(fn: (f: Record<string, unknown>) => void) {
        frames.add(fn);
        return () => frames.delete(fn);
      },
      emit(f: Record<string, unknown>) {
        for (const fn of Array.from(frames)) fn(f);
      },
      async configure(patch: Record<string, unknown>) {
        events.push(`cfg:${String(patch.model)}`);
        return { model: patch.model as string | undefined, configOptions: {}, updatedAt: Date.now() };
      },
      async rawCommand(cmd: Record<string, unknown>) {
        if (cmd.type === 'get_state') {
          return { success: true, data: { planModeEnabled: state.plan, isStreaming: state.isStreaming, isSettled: !state.isStreaming, goal: null } };
        }
        if (cmd.type === 'set_plan_mode') {
          state.plan = cmd.enabled === true;
          events.push(state.plan ? 'enter_plan' : 'exit_plan');
          return { success: true, data: { enabled: state.plan } };
        }
        if (cmd.type === 'prompt') {
          const msg = String(cmd.message);
          if (msg.startsWith('/plan')) {
            if (msg === '/plan on') state.plan = true;
            if (msg === '/plan off') state.plan = false;
            return { success: true, data: {} };
          }
          if (msg.startsWith('Execute the approved plan') || msg.startsWith('RUN_PLAN::')) {
            state.execPrompts.push(msg);
            events.push('exec_prompt');
          } else {
            events.push('plan_prompt');
            const md = '# No-dialog Plan\n\n- Step A: build\n- Step B: test';
            const t = setTimeout(() => {
              handle.emit({ type: 'message_end', message: { role: 'assistant', content: [{ type: 'text', text: md }] } });
              handle.emit({ type: 'session_settled' });
            }, 5);
            timers.push(t);
          }
          return { success: true, data: {} };
        }
        return { success: false, error: 'unknown' };
      },
    };

    const res = await runOmpPlanThenApprove({
      handle,
      objective: 'Implement cache layer',
      executionModel: 'prov/coder',
      executionPrompt: (md) => `RUN_PLAN::${md}`,
      planTimeoutMs: 3_000,
    });

    expect(res.approved).toBe(true);
    expect(res.approvedViaDialog).toBe(false);
    expect(res.planModeExited).toBe(true);
    expect(res.planMarkdown).toContain('Step A: build');
    expect(res.artifactPath).toBe('local://PLAN.md');
    expect(res.executionStarted).toBe(true);
    expect(res.executionPromptSent).toBe(true);
    expect(state.execPrompts).toHaveLength(1);
    expect(state.execPrompts[0]).toContain('# No-dialog Plan');
    expect(events.indexOf('enter_plan')).toBeLessThan(events.indexOf('plan_prompt'));
    expect(events.indexOf('exit_plan')).toBeLessThan(events.indexOf('cfg:prov/coder'));
    expect(events.indexOf('cfg:prov/coder')).toBeLessThan(events.indexOf('exec_prompt'));
    expect(frames.size).toBe(0);
  });
});
