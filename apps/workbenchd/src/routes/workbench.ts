import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { workbenchControlSpecs } from '@wb/contracts/control/registry';
import type { ControlRouter } from '@wb/contracts/control/core';
import type { TaskSpec } from '@wb/contracts/task';
import type { AcceptanceContract } from '@wb/contracts/acceptance';
import type { RunService } from '../services/run-service.js';
import type { M3Services } from '../composition-m3.js';
import type { SessionService } from '@wb/orchestration/session-service';
import { createMissionReadModel } from '../services/mission-read-model.js';
import { resolvePoolControlService } from './pool.js';

interface LaunchRequest {
  goal: string;
  title?: string | undefined;
  taskId?: string | undefined;
  cwd?: string | undefined;
  mode: 'autonomy' | 'workflow' | 'session';
  driverKind?: string | undefined;
  autonomyProfile: 'A0' | 'A1' | 'A2' | 'A3' | 'A4';
  isolationMode: 'auto' | 'worktree' | 'pool' | 'in-place';
  template?: string | undefined;
  model?: string | undefined;
  acceptanceContract?: AcceptanceContract | undefined;
  verifyCommands?: string[] | undefined;
  protectedPaths?: string[] | undefined;
  commands?: Record<string, string[]> | undefined;
  workflowInputs?: Record<string, unknown> | undefined;
  idempotencyKey?: string | undefined;
  autoStart: boolean;
}

interface LaunchResponse {
  taskId: string;
  mode: 'autonomy' | 'workflow' | 'session';
  status: string;
  runId?: string;
  workflowRunId?: string;
  threadId?: string;
  bindingId?: string;
  reused: boolean;
}

function detectDefaultPackageTestCommand(cwd: string): string | null {
  try {
    const pkgPath = path.join(cwd, 'package.json');
    if (!fs.existsSync(pkgPath)) return null;
    const pkg = JSON.parse(fs.readFileSync(pkgPath, 'utf8')) as { scripts?: Record<string, unknown> };
    const testScript = pkg.scripts?.test;
    if (typeof testScript !== 'string' || !testScript.trim() || testScript.includes('exit 0')) return null;
    if (fs.existsSync(path.join(cwd, 'pnpm-lock.yaml'))) return 'pnpm test';
    if (fs.existsSync(path.join(cwd, 'yarn.lock'))) return 'yarn test';
    return 'npm test';
  } catch {
    return null;
  }
}

export function buildDefaultAutonomyContract(req: LaunchRequest): AcceptanceContract | undefined {
  if (req.acceptanceContract) return req.acceptanceContract;
  const criteria: AcceptanceContract['criteria'] = [];
  if (Array.isArray(req.verifyCommands) && req.verifyCommands.length > 0) {
    req.verifyCommands.slice(0, 20).forEach((cmd, idx) => {
      if (cmd.trim()) {
        criteria.push({
          id: `verify-cmd-${idx + 1}`,
          kind: 'test',
          text: cmd.slice(0, 500),
          required: true,
          params: { command: cmd },
        });
      }
    });
  } else if (req.cwd) {
    const cmd = detectDefaultPackageTestCommand(req.cwd);
    if (cmd) {
      criteria.push({
        id: 'default-tests',
        kind: 'test',
        text: `Core runs repository test command independently: ${cmd}`,
        required: true,
        params: { command: cmd },
      });
    }
  }
  if (criteria.length === 0) return undefined;
  return {
    schemaVersion: 1,
    version: 1,
    criteria,
    protectedPaths: [...new Set(req.protectedPaths ?? [])],
  };
}

export function register(router: ControlRouter, ctx: Record<string, unknown>): void {
  if (!ctx.runService || !ctx.m3Services || !ctx.sessionService) {
    throw new Error('routes/workbench.ts requires runService, m3Services and sessionService');
  }
  const rs = ctx.runService as RunService;
  const m3 = ctx.m3Services as M3Services;
  const ss = ctx.sessionService as SessionService;

  const pool = resolvePoolControlService(ctx);
  const verifyService = ctx.verifyService as { listDevices?: (req: Record<string, unknown>) => unknown } | undefined;
  const readModel = createMissionReadModel({
    runService: rs,
    gatesService: ctx.gatesService as never,
    ...(pool ? { poolList: (req: Record<string, unknown>) => pool.list(req) } : {}),
    ...(verifyService && typeof verifyService.listDevices === 'function'
      ? { deviceList: () => verifyService.listDevices!({}) }
      : {}),
  });

  const inflight = new Map<string, Promise<LaunchResponse>>();

  async function doLaunch(req: LaunchRequest): Promise<LaunchResponse> {
    const mode = req.mode ?? 'autonomy';
    const driverKind = req.driverKind ?? 'omp-rpc';
    let taskId = req.taskId;
    let taskStatus = 'ready';
    let reusedTask = false;

    if (taskId) {
      const existing = rs.getTask({ taskId });
      taskStatus = String(existing.task.status ?? 'ready');
      reusedTask = true;
    } else {
      const contract = mode === 'autonomy' ? buildDefaultAutonomyContract(req) : undefined;
      const spec: TaskSpec = {
        title: (req.title && req.title.trim()) || req.goal.trim().slice(0, 60) || 'Workbench task',
        objective: req.goal,
        autonomyProfile: req.autonomyProfile ?? 'A2',
        budget: {},
        labels: [mode === 'autonomy' ? 'autonomy' : mode === 'workflow' ? 'workflow' : 'session', `isolation:${req.isolationMode ?? 'auto'}`],
        ...(req.cwd !== undefined ? { cwd: req.cwd } : {}),
        ...(req.driverKind !== undefined ? { driverKind: req.driverKind } : {}),
        ...(contract !== undefined ? { acceptanceContract: contract } : {}),
        metadata: {
          isolationMode: req.isolationMode ?? 'auto',
          launchMode: mode,
          launchSource: 'workbench.launch',
          ...(Array.isArray(req.verifyCommands) && req.verifyCommands.length > 0 ? { verifyCommands: req.verifyCommands } : {}),
          ...(Array.isArray(req.protectedPaths) && req.protectedPaths.length > 0 ? { protectedPaths: req.protectedPaths } : {}),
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
      return { taskId, mode, status: taskStatus, reused: reusedTask };
    }

    if (mode === 'autonomy') {
      const sub = await rs.submitPrompt({ taskId, text: req.goal });
      return {
        taskId,
        mode,
        status: String(sub.status ?? 'running') || 'running',
        runId: sub.runId,
        reused: reusedTask,
      };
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

  router.register(workbenchControlSpecs['workbench.overview']!, async (req: unknown) => {
    return readModel.overview((req ?? {}) as { limit?: number });
  });
  router.register(workbenchControlSpecs['workbench.mission']!, (req: unknown) => {
    const r = (req ?? {}) as { taskId: string };
    return readModel.mission(r.taskId);
  });
  router.register(workbenchControlSpecs['workbench.resources']!, async () => {
    return readModel.resources();
  });
}
