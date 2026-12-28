import { sessionControlSpecs } from '@wb/contracts/control/session';
import type { ControlMethodSpec, ControlRouter } from '@wb/contracts/control/core';
import type { SessionService } from '@wb/orchestration/session-service';

export function register(router: ControlRouter, ctx: Record<string, unknown>): void {
  const ss = ctx.sessionService as SessionService | undefined;
  if (!ss) throw new Error('routes/session.ts requires ctx.sessionService to be initialized');

  const specs = (ctx.sessionControlSpecs as Record<string, ControlMethodSpec> | undefined) ?? sessionControlSpecs;

  const handlers: Record<string, (req: never, rctx: unknown) => unknown> = {
    'thread.open': (req) => ss.openOrAttach(req as Parameters<SessionService['openOrAttach']>[0]),
    'thread.prompt': (req) => ss.prompt(req as Parameters<SessionService['prompt']>[0]),
    'thread.steer': (req) => ss.steer(req as Parameters<SessionService['steer']>[0]),
    'thread.cancel': (req) => ss.interrupt(req as { threadId: string; bindingId?: string; reason?: string }),
    'thread.switchDriver': (req) => ss.switchDriver(req as Parameters<SessionService['switchDriver']>[0]),
    'thread.fork': (req) => ss.forkThread(req as Parameters<SessionService['forkThread']>[0]),
    'thread.close': (req) => ss.close(req as { threadId?: string; bindingId?: string; park?: boolean }),
    'thread.attachObserved': (req) => ss.attachObserved(req as { path: string; threadId?: string; sessionId?: string }),
    'thread.list': (req) => {
      const r = req as { taskId?: string; limit?: number };
      return ss.listThreadsInfo({ ...(r.taskId !== undefined ? { taskId: r.taskId } : {}), ...(r.limit !== undefined ? { limit: r.limit } : {}) });
    },
    'context.preview': (req) => ss.previewCapsule(req as Parameters<SessionService['previewCapsule']>[0]),
    'thread.events': (req, rctx) => {
      const r = req as { threadId: string; afterSeq: number; limit: number };
      const sig = (rctx as { signal?: AbortSignal } | undefined)?.signal;
      return ss.subscribeThreadEvents({ threadId: r.threadId, afterSeq: r.afterSeq, limit: r.limit, ...(sig !== undefined ? { signal: sig } : {}) });
    },
    'context.get': (req) => {
      const r = req as { threadId: string; byteBudget: number };
      return ss.getContextSummary(r.threadId, r.byteBudget);
    },
    'context.events': (req) => {
      const r = req as { threadId: string; afterSeq: number; beforeSeq?: number; limit: number };
      return ss.getThreadEvents({ threadId: r.threadId, afterSeq: r.afterSeq, limit: r.limit, ...(r.beforeSeq !== undefined ? { beforeSeq: r.beforeSeq } : {}) });
    },
  };

  for (const spec of Object.values(specs)) {
    const handler = handlers[spec.name];
    if (!handler) throw new Error(`routes/session.ts missing handler for session spec '${spec.name}'`);
    router.register(spec, handler as never);
  }
}
