import crypto from 'node:crypto';
import { workbenchControlSpecs } from '@wb/contracts/control/registry';
import type { ControlRouter } from '@wb/contracts/control/core';
import type { TaskSpec } from '@wb/contracts/task';
import type { RunService } from '../services/run-service.js';
import type { M3Services } from '../composition-m3.js';
import type { SessionService } from '@wb/orchestration/session-service';

interface LaunchRequest {
  goal: string;
  title?: string | undefined;
  taskId?: string | undefined;
  cwd?: string | undefined;
  mode: 'workflow' | 'session';
  driverKind?: string | undefined;
  autonomyProfile: 'A0' | 'A1' | 'A2' | 'A3' | 'A4';
  isolationMode: 'auto' | 'worktree' | 'pool' | 'in-place';
  template?: string | undefined;
  model?: string | undefined;
  commands?: Record<string, string[]> | undefined;
  workflowInputs?: Record<string, unknown> | undefined;
  idempotencyKey?: string | undefined;
  autoStart: boolean;
}

interface LaunchResponse {
  taskId: string;
  mode: 'workflow' | 'session';
  status: string;
  workflowRunId?: string;
  threadId?: string;
  bindingId?: string;
  reused: boolean;
}

export function register(router: ControlRouter, ctx: Record<string, unknown>): void {
  if (!ctx.runService || !ctx.m3Services || !ctx.sessionService) {
    throw new Error('routes/workbench.ts requires runService, m3Services and sessionService');
  }
  const rs = ctx.runService as RunService;
  const m3 = ctx.m3Services as M3Services;
  const ss = ctx.sessionService as SessionService;

  const inflight = new Map<string, Promise<LaunchResponse>>();

  async function doLaunch(req: LaunchRequest): Promise<LaunchResponse> {
    const mode = req.mode ?? 'workflow';
    const driverKind = req.driverKind ?? 'omp-rpc';
    let taskId = req.taskId;
    let taskStatus = 'ready';
    let reusedTask = false;

    if (taskId) {
      const existing = rs.getTask({ taskId });
      taskStatus = String(existing.task.status ?? 'ready');
      reusedTask = true;
    } else {
      const spec: TaskSpec = {
        title: (req.title && req.title.trim()) || req.goal.trim().slice(0, 60) || 'Workbench task',
        objective: req.goal,
        autonomyProfile: req.autonomyProfile ?? 'A2',
        budget: {},
        labels: [mode === 'workflow' ? 'workflow' : 'session', `isolation:${req.isolationMode ?? 'auto'}`],
        ...(req.cwd !== undefined ? { cwd: req.cwd } : {}),
        ...(req.driverKind !== undefined ? { driverKind: req.driverKind } : {}),
        metadata: {
          isolationMode: req.isolationMode ?? 'auto',
          launchSource: 'workbench.launch',
        },
      };
      const commandId = req.idempotencyKey
        ? `wb_launch_${crypto.createHash('sha256').update(req.idempotencyKey).digest('hex').slice(0, 24)}`
        : undefined;
      const created = rs.createTask({ spec, ...(commandId !== undefined ? { commandId } : {}) });
      taskId = created.taskId;
      taskStatus = String(created.status ?? 'ready');
    }

    if (req.autoStart === false) {
      const base: LaunchResponse = { taskId, mode, status: taskStatus, reused: reusedTask };
      return base;
    }

    if (mode === 'workflow') {
      const started = await m3.workflowManager.start({
        template: req.template ?? 'end-to-end',
        task: req.goal,
        taskId,
        ...(req.cwd !== undefined ? { cwd: req.cwd } : {}),
        driverKind,
        ...(req.commands !== undefined ? { commands: req.commands } : {}),
        inputs: { ...req.workflowInputs, isolationMode: req.isolationMode ?? 'auto' },
      });
      return {
        taskId,
        mode,
        status: String(started.status ?? 'running'),
        workflowRunId: started.runId,
        reused: reusedTask,
      };
    }

    const cwd = req.cwd ?? process.cwd();
    const opened = await ss.openOrAttach({
      cwd,
      driverKind,
      mode: 'managed',
      taskId,
      ...(req.model !== undefined ? { model: req.model } : {}),
    });
    void ss
      .prompt({
        threadId: opened.threadId,
        bindingId: opened.bindingId,
        text: req.goal,
      })
      .catch((err) => {
        process.stderr.write(`workbench.launch session prompt failed (${opened.threadId}): ${err instanceof Error ? err.message : String(err)}\n`);
      });

    return {
      taskId,
      mode,
      status: 'running',
      threadId: opened.threadId,
      bindingId: opened.bindingId,
      reused: reusedTask,
    };
  }

  router.register(workbenchControlSpecs['workbench.launch']!, async (req: unknown, rctx: unknown) => {
    const parsed = req as LaunchRequest;
    const key = parsed.idempotencyKey;
    if (!key) return doLaunch(parsed);
    const principalId = ((rctx as { callerScope?: { principalId?: string } } | undefined)?.callerScope?.principalId) ?? 'local';
    const cacheKey = `${principalId}:${key}`;
    const hit = inflight.get(cacheKey);
    if (hit) {
      const prior = await hit;
      return { ...prior, reused: true };
    }
    const p = doLaunch(parsed);
    inflight.set(cacheKey, p);
    try {
      return await p;
    } catch (err) {
      inflight.delete(cacheKey);
      throw err;
    }
  });
}
