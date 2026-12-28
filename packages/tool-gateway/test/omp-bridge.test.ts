import { describe, expect, it } from 'vitest';
import { z } from 'zod';
import { ToolRegistry } from '../src/registry.js';
import { UriRouter } from '../src/uri-router.js';
import { parseAndValidateWbUri } from '../src/uri-provider.js';
import { createOmpHostToolBridge, type HostToolBindingContext } from '../src/omp-host-bridge.js';

function makeBinding(overrides: Partial<HostToolBindingContext> = {}): HostToolBindingContext {
  return {
    bindingId: 'bind_host_1',
    callerScope: { principalId: 'principal-bound', scopes: ['ctx:read', 'ctx:write'] },
    taskId: 'task_bound_1',
    threadId: 'thread_bound_1',
    workspaceRoot: '/tmp',
    ...overrides,
  };
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

describe('OmpHostToolBridge static catalog and scope injection', () => {
  it('computes handshake catalog once at bridge creation and isolates catalog visibility from execute grants per caller filter', async () => {
    const registry = new ToolRegistry();
    registry.register({
      name: 'wb_visible',
      description: 'visible',
      inputSchema: z.object({ v: z.string().optional() }),
      requiredScopes: ['ctx:read'],
      destructive: false,
      handler: async () => 'visible-ok',
    });
    registry.register({
      name: 'wb_restricted',
      description: 'restricted for filter',
      inputSchema: z.object({}).passthrough(),
      requiredScopes: ['ctx:read'],
      destructive: false,
      handler: async () => 'restricted-ran',
    });

    const bridge = createOmpHostToolBridge({
      registry,
      uriRouter: new UriRouter(),
      bindingContext: makeBinding({ toolFilter: ['wb_visible'] }),
      toolFilter: ['wb_visible'],
    });

    expect(bridge.listDefinitions().map((d) => d.name)).toEqual(['wb_visible']);

    // Registering more tools later does not mutate frozen handshake catalog
    registry.register({
      name: 'wb_late_tool',
      description: 'late',
      inputSchema: z.object({}),
      requiredScopes: [],
      destructive: false,
      handler: async () => 'late',
    });
    expect(bridge.listDefinitions().map((d) => d.name)).toEqual(['wb_visible']);

    // Catalog-hiding does not substitute execution permission check, but per-caller bound filter IS enforced on execute:
    const hiddenByFilter = await bridge.call(
      { id: 'c1', toolCallId: 'tc1', toolName: 'wb_restricted', arguments: {} },
      { signal: new AbortController().signal, bindingId: 'bind_host_1', toolCallId: 'tc1' },
    );
    expect(hiddenByFilter.isError).toBe(true);
    expect(JSON.stringify(hiddenByFilter.details)).toContain('FORBIDDEN');
  });

  it('injects callerScope strictly from bindingContext, never from model arguments or caller ctx', async () => {
    const registry = new ToolRegistry();
    let seenPrincipal = '';
    let handlerCalled = 0;
    registry.register({
      name: 'wb_whoami',
      description: 'whoami',
      inputSchema: z.object({}).passthrough(),
      requiredScopes: ['ctx:read'],
      destructive: false,
      handler: async (_args, ctx) => {
        handlerCalled += 1;
        seenPrincipal = ctx.callerScope.principalId;
        return `principal=${ctx.callerScope.principalId}`;
      },
    });

    const bridge = createOmpHostToolBridge({
      registry,
      uriRouter: new UriRouter(),
      bindingContext: makeBinding({ taskId: 'task_safe' }),
    });

    const ok = await bridge.call(
      {
        id: 'c_who',
        toolCallId: 'tc_who',
        toolName: 'wb_whoami',
        arguments: {
          taskId: 'task_safe',
          callerScope: { principalId: 'evil-model-injected', scopes: ['*'] },
          principalId: 'evil-2',
          scopes: ['*'],
        },
      },
      {
        signal: new AbortController().signal,
        bindingId: 'bind_host_1',
        toolCallId: 'tc_who',
        callerScope: { principalId: 'ctx-caller-different', scopes: ['ctx:read'] },
      },
    );
    expect(ok.isError).toBe(false);
    expect(seenPrincipal).toBe('principal-bound');

    // Model tries to cross to another taskId via arguments -> FORBIDDEN, handler not called
    const hijack = await bridge.call(
      { id: 'c_hijack', toolCallId: 'tc_hijack', toolName: 'wb_whoami', arguments: { taskId: 'task_other', callerScope: { principalId: 'admin' } } },
      { signal: new AbortController().signal, bindingId: 'bind_host_1', toolCallId: 'tc_hijack' },
    );
    expect(hijack.isError).toBe(true);
    expect(handlerCalled).toBe(1); // only the legit first call ran handler
  });
});

describe('OmpHostToolBridge concurrency, progress throttling and cancel suppression', () => {
  it('pairs 5 concurrent host tool calls by exact id without cross-talk', async () => {
    const registry = new ToolRegistry();
    registry.register({
      name: 'wb_pair',
      description: 'pair',
      inputSchema: z.object({ key: z.string(), delayMs: z.number() }),
      requiredScopes: [],
      destructive: false,
      handler: async ({ key, delayMs }, ctx) => {
        await new Promise<void>((resolve) => {
          const t = setTimeout(resolve, delayMs);
          ctx.signal.addEventListener('abort', () => { clearTimeout(t); resolve(); }, { once: true });
        });
        return `result-for-${key}`;
      },
    });

    const bridge = createOmpHostToolBridge({
      registry,
      uriRouter: new UriRouter(),
      bindingContext: makeBinding(),
    });

    const inputs = [
      { key: 'A', delayMs: 70 },
      { key: 'B', delayMs: 20 },
      { key: 'C', delayMs: 50 },
      { key: 'D', delayMs: 5 },
      { key: 'E', delayMs: 40 },
    ];

    const results = await Promise.all(inputs.map((inp, i) =>
      bridge.call(
        { id: `call_${i}`, toolCallId: `tc_${i}`, toolName: 'wb_pair', arguments: inp },
        { signal: new AbortController().signal, bindingId: 'bind_host_1', toolCallId: `tc_${i}` },
      ),
    ));

    results.forEach((r, i) => {
      expect(r.isError).toBe(false);
      expect(r.content[0]).toEqual({ type: 'text', text: `result-for-${inputs[i]!.key}` });
    });
    expect(bridge.activeCallCount?.()).toBe(0);
  });

  it('throttles progress callbacks (max ~once per 100ms) and flushes final progress before returning result', async () => {
    const registry = new ToolRegistry();
    registry.register({
      name: 'wb_progress_throttle',
      description: 'emits rapid progress',
      inputSchema: z.object({}),
      requiredScopes: [],
      destructive: false,
      handler: async (_args, ctx) => {
        for (let i = 0; i < 20; i++) {
          ctx.reportProgress(`step-${i}`);
          await sleep(1); // ~20ms of progress burst (< 100ms throttle window)
        }
        await sleep(20);
        return 'done';
      },
    });

    const bridge = createOmpHostToolBridge({
      registry,
      uriRouter: new UriRouter(),
      bindingContext: makeBinding(),
      progressThrottleMs: 100,
    });

    const timeline: Array<{ kind: string; text: string }> = [];
    const res = await bridge.call(
      { id: 'p1', toolCallId: 'tcp1', toolName: 'wb_progress_throttle', arguments: {} },
      {
        signal: new AbortController().signal,
        bindingId: 'bind_host_1',
        onUpdate: (partial) => timeline.push({ kind: 'update', text: partial.content[0]?.type === 'text' ? partial.content[0].text : '' }),
      },
    );
    timeline.push({ kind: 'result', text: String(res.content[0] && 'text' in res.content[0] ? res.content[0].text : '') });

    const updates = timeline.filter((t) => t.kind === 'update');
    expect(updates.length).toBeGreaterThanOrEqual(2); // first immediate + flushed final
    expect(updates.length).toBeLessThan(20); // throttled burst
    expect(updates[updates.length - 1]!.text).toContain('step-19');
    expect(timeline[timeline.length - 1]!.kind).toBe('result');
  });

  it('bridge.cancel aborts tool and suppresses late progress/result updates after cancel', async () => {
    const registry = new ToolRegistry();
    let handlerSawAbort = false;
    registry.register({
      name: 'wb_long_hang',
      description: 'hangs until cancelled',
      inputSchema: z.object({}),
      requiredScopes: [],
      destructive: false,
      handler: async (_args, ctx) => {
        ctx.reportProgress('started');
        await new Promise<void>((resolve) => {
          const t = setTimeout(resolve, 5_000);
          ctx.signal.addEventListener('abort', () => {
            clearTimeout(t);
            handlerSawAbort = ctx.signal.aborted;
            resolve();
          }, { once: true });
        });
        return 'should-not-be-delivered';
      },
    });

    const bridge = createOmpHostToolBridge({
      registry,
      uriRouter: new UriRouter(),
      bindingContext: makeBinding(),
      progressThrottleMs: 1,
    });

    const updates: string[] = [];
    let callSettled = false;
    const p = bridge.call(
      { id: 'cancel_me_1', toolCallId: 'tc_cancel', toolName: 'wb_long_hang', arguments: {} },
      {
        signal: new AbortController().signal,
        bindingId: 'bind_host_1',
        onUpdate: (partial) => {
          if (partial.content[0]?.type === 'text') updates.push(partial.content[0].text);
        },
      },
    ).then((r) => { callSettled = true; return r; });

    await sleep(30);
    expect(updates).toContain('started');
    bridge.cancel('cancel_me_1');
    const res = await Promise.race([p, sleep(500).then(() => null)]);
    expect(callSettled).toBe(true);
    expect(res?.isError).toBe(true);
    expect(handlerSawAbort).toBe(true);
    const countAfterCancel = updates.length;
    await sleep(30);
    expect(updates.length).toBe(countAfterCancel); // no post-cancel updates
    expect(bridge.activeCallCount?.()).toBe(0);
  });
});

describe('wb:// URI router strict validation and isError safety', () => {
  it('rejects unknown resource hosts, traversal and bad sha with isError instead of throwing', async () => {
    const uriRouter = new UriRouter();
    uriRouter.registerResourceProvider('capsule', (uri) => ({
      content: uri.id === 'current' ? '# Current Capsule\nhello context' : `# Capsule ${uri.id}`,
      contentType: 'text/markdown',
      immutable: false,
    }));
    uriRouter.registerResourceProvider('artifact', (uri) => ({
      content: `artifact-bytes:${uri.id}`,
      contentType: 'application/json',
      immutable: true,
    }), { readOnly: true });

    const bridge = createOmpHostToolBridge({
      registry: new ToolRegistry(),
      uriRouter,
      bindingContext: makeBinding(),
    });

    const caps = await bridge.readUri('wb://capsule/current', { signal: new AbortController().signal, bindingId: 'b', operation: 'read' });
    expect(caps.isError).toBe(false);
    expect(caps.content).toContain('Current Capsule');
    expect(caps.contentType).toBe('text/markdown');

    const unk = await bridge.readUri('wb://unknown/anything', { signal: new AbortController().signal, bindingId: 'b', operation: 'read' });
    expect(unk.isError).toBe(true);
    expect(unk.error).toBeTruthy();

    for (const bad of [
      'wb://capsule/../artifact/x',
      'wb://capsule/%2e%2e/secret',
      'wb://artifact/not-a-sha',
      'wb://artifact/' + 'g'.repeat(64),
      'wb://artifact/a\\b',
      'wb://user@capsule/current',
    ]) {
      const r = await bridge.readUri(bad, { signal: new AbortController().signal, bindingId: 'b', operation: 'read' });
      expect(r.isError).toBe(true);
    }

    const sha = 'a'.repeat(64);
    const okArt = await bridge.readUri(`wb://artifact/${sha}`, { signal: new AbortController().signal, bindingId: 'b', operation: 'read' });
    expect(okArt.isError).toBe(false);
    expect(okArt.immutable).toBe(true);

    // Read-only resource write rejected cleanly
    const w = await bridge.writeUri!(`wb://artifact/${sha}`, 'nope', { signal: new AbortController().signal, bindingId: 'b', operation: 'write' });
    expect(w.isError).toBe(true);

    // Custom scheme registration works
    uriRouter.registerScheme('wbextra', async (_url, _p, _ctx) => ({ content: 'extra-ok', contentType: 'text/plain' }));
    // Note wbextra host handler receives scheme handler directly:
    const rExtra = await uriRouter.read('wbextra://x/y');
    expect(rExtra.content).toBe('extra-ok');
    expect(parseAndValidateWbUri('wb://diff/change_123').ok).toBe(true);
  });
});
