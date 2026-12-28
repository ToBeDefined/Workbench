import type { ControlMethodSpec, ControlRouter } from '@wb/contracts/control/core';
import type { TaskSpec, TaskStatus } from '@wb/contracts/task';

interface RunServiceRouteApi {
  health(): Record<string, unknown>;
  metrics(): Record<string, unknown>;
  createTask(req: { commandId?: string; spec: TaskSpec }): { taskId: string; status: TaskStatus };
  listTasks(req: { status?: TaskStatus; limit: number }): { tasks: unknown[] };
  getTask(req: { taskId: string }): { task: unknown; recentRuns: unknown[]; openGates: unknown[] };
  cancelTask(req: { taskId: string; reason?: string }): Promise<{ taskId: string; status: TaskStatus; cancelled: boolean }>;
  cancelRun(req: { runId: string; reason?: string }): Promise<{ runId: string; status: string; cancelled: boolean }>;
  resumeRun(req: { runId: string; reason?: string }): { runId: string; status: string };
  submitPrompt(req: {
    commandId?: string;
    taskId?: string;
    threadId?: string;
    runId?: string;
    text: string;
    mode?: 'auto' | 'steer' | 'interrupt';
  }): Promise<{ localPromptId: string; status: string; logicalTurnKey?: string; runId: string }> | { localPromptId: string; status: string; logicalTurnKey?: string; runId: string };
  resolveGate(req: {
    gateId: string;
    choice: string;
    note?: string;
    expectedRevision?: number;
    idempotencyKey?: string;
    actionDigest?: string;
  }): { gateId: string; status: string; resolution?: unknown };
  subscribeEvents(req: { afterSeq: number; threadId?: string; taskId?: string; runId?: string }): AsyncIterable<unknown>;
  subscribeLive(req: { bindingId?: string; taskId?: string; threadId?: string; runId?: string }): AsyncIterable<unknown>;
}

export function register(router: ControlRouter, ctx: Record<string, unknown>): void {
  const rs = ctx.runService as RunServiceRouteApi;
  const specs = ctx.coreControlSpecs as Record<string, ControlMethodSpec>;
  const spec = (name: string): ControlMethodSpec => {
    const s = specs[name];
    if (!s) throw new Error(`coreControlSpecs missing '${name}'`);
    return s;
  };

  router.register(spec('system.health'), () => rs.health());
  router.register(spec('system.metrics'), () => rs.metrics());
  router.register(spec('task.create'), (req: { commandId?: string; spec: TaskSpec }) => rs.createTask(req));
  router.register(spec('task.list'), (req: { status?: TaskStatus; limit: number }) => rs.listTasks(req));
  router.register(spec('task.get'), (req: { taskId: string }) => rs.getTask(req));
  router.register(spec('task.cancel'), (req: { taskId: string; reason?: string }) => rs.cancelTask(req));
  router.register(spec('run.cancel'), (req: { runId: string; reason?: string }) => rs.cancelRun(req));
  router.register(spec('run.resume'), (req: { runId: string; reason?: string }) => rs.resumeRun(req));
  router.register(
    spec('prompt.submit'),
    (req: { commandId?: string; taskId?: string; threadId?: string; runId?: string; text: string; mode?: 'auto' | 'steer' | 'interrupt' }) => rs.submitPrompt(req),
  );
  router.register(
    spec('gate.resolve'),
    (req: { gateId: string; choice: string; note?: string; expectedRevision?: number; idempotencyKey?: string; actionDigest?: string }) =>
      rs.resolveGate(req),
  );
  router.register(
    spec('events.subscribe'),
    (req: { afterSeq: number; threadId?: string; taskId?: string; runId?: string }) => rs.subscribeEvents(req),
  );
  router.register(
    spec('live.subscribe'),
    (req: { bindingId?: string; taskId?: string; threadId?: string; runId?: string }) => rs.subscribeLive(req),
  );
}
