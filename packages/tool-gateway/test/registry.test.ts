import { createHash } from 'node:crypto';
import { describe, expect, it } from 'vitest';
import { z } from 'zod';
import type { CallerScope } from '@wb/contracts/policy';
import { ArtifactRefSchema } from '@wb/contracts/evidence';
import { ToolRegistry } from '../src/registry.js';
import { validateToolParametersJsonSchema } from '../src/json-schema.js';
import { ToolGatewayError, type ArtifactSink, type ToolAuditRecord, type ToolCallContextInput } from '../src/types.js';

function scope(scopes: string[], extra: Partial<CallerScope> = {}): CallerScope {
  return { principalId: 'caller-1', scopes, ...extra };
}

function ctx(callerScope: CallerScope, extra: Partial<ToolCallContextInput> = {}): ToolCallContextInput {
  return { callerScope, ...extra };
}

async function expectGatewayError(p: Promise<unknown>, code: string, reasonCode?: string): Promise<ToolGatewayError> {
  try {
    await p;
  } catch (err) {
    expect(err).toBeInstanceOf(ToolGatewayError);
    const ge = err as ToolGatewayError;
    expect(ge.code).toBe(code);
    if (reasonCode) expect(ge.reasonCode).toBe(reasonCode);
    return ge;
  }
  throw new Error(`expected rejection with ${code}, but promise resolved`);
}

class InMemoryArtifactSink implements ArtifactSink {
  readonly store = new Map<string, { text: string; bytes: number }>();
  puts = 0;

  async putText(text: string): Promise<{ sha256: string; sizeBytes: number; relPath: string }> {
    this.puts += 1;
    const buf = Buffer.from(text, 'utf8');
    const sha256 = createHash('sha256').update(buf).digest('hex');
    this.store.set(sha256, { text, bytes: buf.byteLength });
    return { sha256, sizeBytes: buf.byteLength, relPath: `artifacts/${sha256.slice(0, 2)}/${sha256}` };
  }
}

describe('ToolRegistry registration, JSON Schema export and static catalog', () => {
  it('exports draft-07 parameters without $schema, converts date, inlines non-recursive refs and resolves recursive refs', () => {
    const r = new ToolRegistry();
    const inner = z.object({ label: z.string() });
    r.register({
      name: 'wb_demo_schema',
      description: 'schema demo',
      inputSchema: z.object({
        path: z.string().min(1),
        limit: z.number().int().positive().optional(),
        when: z.date().optional(),
        meta: inner.optional(),
        meta2: inner.optional(),
      }).strict(),
      requiredScopes: [],
      destructive: false,
      handler: async () => 'ok',
    });

    const list = r.listForRole();
    expect(list).toHaveLength(1);
    const params = list[0]!.parameters;
    expect(params.type).toBe('object');
    expect(params.$schema).toBeUndefined();
    expect(params.$defs).toBeUndefined();
    expect(params.properties).toMatchObject({
      path: { type: 'string', minLength: 1 },
      when: { type: 'string', format: 'date-time' },
    });
    const v = validateToolParametersJsonSchema(params);
    expect(v.issues).toEqual([]);
    expect(v.ok).toBe(true);
    expect(list[0]!.inputSchema).toEqual(params);
    expect(list[0]!.annotations).toEqual({ readOnlyHint: true, destructiveHint: false });
  });

  it('supports recursive schemas with valid draft-07 definitions and rejects non-object root schemas', () => {
    const r = new ToolRegistry();
    const NodeSchema: z.ZodType<{ name: string; children?: unknown[] }> = z.lazy(() =>
      z.object({ name: z.string(), children: z.array(NodeSchema).optional() }),
    );
    r.register({
      name: 'wb_tree',
      description: 'tree input',
      inputSchema: z.object({ root: NodeSchema }),
      requiredScopes: [],
      destructive: false,
      handler: async () => ({ content: [{ type: 'text', text: 'ok' }] }),
    });
    const params = r.listForRole()[0]!.parameters;
    expect(validateToolParametersJsonSchema(params).ok).toBe(true);
    expect(params.definitions).toBeDefined();

    expect(() => r.register({ name: 'bad_root', description: 'x', inputSchema: z.string(), requiredScopes: [], destructive: false, handler: async () => 'x' }))
      .toThrowError(ToolGatewayError);
  });

  it('enforces tool name <=64, character pattern, duplicate registration and namespace prefix conflicts', () => {
    const r = new ToolRegistry();
    const base = { description: 'd', inputSchema: z.object({}), requiredScopes: [] as string[], destructive: false, handler: async () => 'ok' };
    expect(() => r.register({ ...base, name: 'a'.repeat(65) })).toThrowError(/65|64|name/);
    expect(() => r.register({ ...base, name: '9leading_digit' })).toThrowError(ToolGatewayError);
    expect(() => r.register({ ...base, name: 'bad name with spaces' })).toThrowError(ToolGatewayError);

    r.register({ ...base, name: 'wb_fs_read' });
    expect(() => r.register({ ...base, name: 'wb_fs_read' })).toThrowError(ToolGatewayError);
    r.register({ ...base, name: 'wb_fs_read', description: 'replaced' }, { override: true });
    expect(r.get('wb_fs_read')?.description).toBe('replaced');

    // snake_case sibling sharing underscores is allowed
    r.register({ ...base, name: 'git_status' });
    r.register({ ...base, name: 'git_status_porcelain' });
    // hierarchical namespace prefix collision rejected
    r.register({ ...base, name: 'wb.fs' });
    expect(() => r.register({ ...base, name: 'wb.fs.read' })).toThrowError(ToolGatewayError);
    r.register({ ...base, name: 'mcp.fs' });
    expect(() => r.register({ ...base, name: 'mcp.fs.read' })).toThrowError(ToolGatewayError);
    expect(() => r.register({ ...base, name: 'mcp_extra' })).not.toThrowError();
    expect(() => r.register({ ...base, name: 'mcp' })).toThrowError(ToolGatewayError);

    expect(r.unregister('git_status')).toBe(true);
    expect(r.unregister('git_status')).toBe(false);
    expect(r.has('git_status')).toBe(false);
  });
});

describe('ToolRegistry permissions, scopes and catalog/execution separation', () => {
  function makeRegistry() {
    const r = new ToolRegistry();
    r.register({
      name: 'wb_public',
      description: 'public',
      inputSchema: z.object({ query: z.string().optional() }).strict(),
      requiredScopes: ['ctx:read'],
      destructive: false,
      handler: async (args) => `public:${args.query ?? ''}`,
    });
    r.register({
      name: 'wb_admin',
      description: 'writer only',
      inputSchema: z.object({ id: z.string() }).strict(),
      requiredScopes: ['admin:write'],
      destructive: true,
      roles: ['writer'],
      handler: async (args) => `admin:${args.id}`,
    });
    r.register({
      name: 'wb_hidden_internal',
      description: 'hidden helper',
      inputSchema: z.object({}).strict(),
      requiredScopes: [],
      destructive: false,
      hidden: true,
      handler: async () => 'hidden-ok',
    });
    return r;
  }

  it('hidden-in-catalog tool direct call is FORBIDDEN for that caller, while catalog filtering alone never revokes other callers', async () => {
    const r = makeRegistry();

    // Catalog for restricted profile omits wb_admin
    const catalog = r.listForRole(['wb_public'], 'writer');
    expect(catalog.map((c) => c.name)).toEqual(['wb_public']);

    // Caller bound to that profile filter tries to call hidden tool directly -> FORBIDDEN (even though callerScope has scope!)
    await expectGatewayError(
      r.execute('wb_admin', { id: '1' }, ctx(scope(['ctx:read', 'admin:write']), { toolFilter: ['wb_public'], role: 'writer' })),
      'FORBIDDEN',
    );

    // Deny-list and allow-object forms also enforced at execute
    await expectGatewayError(
      r.execute('wb_public', {}, ctx(scope(['ctx:read']), { toolFilter: { deny: ['wb_public'] } })),
      'FORBIDDEN',
    );
    await expectGatewayError(
      r.execute('wb_public', {}, ctx(scope(['ctx:read']), { toolFilter: { allow: ['wb_other'] } })),
      'FORBIDDEN',
    );

    // Another caller without that restriction still executes -> listForRole never mutated registry permissions
    const ok = await r.execute('wb_admin', { id: '42' }, ctx(scope(['admin:write']), { role: 'writer' }));
    expect(ok.content).toEqual([{ type: 'text', text: 'admin:42' }]);

    // Permission checks never satisfied by hidden directory or rawArgs spoofing
    await expectGatewayError(
      r.execute('wb_admin', { id: '42' }, ctx(scope(['ctx:read']), { role: 'writer' })),
      'FORBIDDEN',
      'insufficient_scope',
    );
    await expectGatewayError(
      r.execute('wb_admin', { id: '42' }, ctx(scope(['admin:write']), { role: 'scout' })),
      'FORBIDDEN',
      'tool_role_forbidden',
    );
    expect(r.listForRole(undefined, 'scout').map((x) => x.name)).not.toContain('wb_admin');

    // Missing callerScope is fail-closed
    await expectGatewayError(
      r.execute('wb_public', {}, { callerScope: undefined as unknown as CallerScope }),
      'FORBIDDEN',
    );

    // Unknown tool -> TOOL_NOT_FOUND
    await expectGatewayError(r.execute('nope', {}, ctx(scope(['ctx:read']))), 'TOOL_NOT_FOUND');
  });

  it('hidden:true tools require explicit tool grant or explicit filter naming and stay out of default catalog', async () => {
    const r = makeRegistry();
    expect(r.listForRole().map((x) => x.name)).not.toContain('wb_hidden_internal');
    await expectGatewayError(r.execute('wb_hidden_internal', {}, ctx(scope(['ctx:read']))), 'FORBIDDEN', 'hidden_tool_requires_grant');
    const ok = await r.execute('wb_hidden_internal', {}, ctx(scope(['tool:wb_hidden_internal'])));
    expect(ok.content[0]).toEqual({ type: 'text', text: 'hidden-ok' });
  });

  it('re-checks Zod input schema on every execute and enforces binding task/thread/binding scope against rawArgs spoofing', async () => {
    const r = new ToolRegistry();
    let calls = 0;
    r.register({
      name: 'wb_scoped_write',
      description: 'bound write',
      inputSchema: z.object({ taskId: z.string(), threadId: z.string().optional(), note: z.string(), callerScope: z.unknown().optional() }).strict(),
      requiredScopes: ['write'],
      destructive: true,
      handler: async (args) => {
        calls += 1;
        return { content: [{ type: 'text', text: `wrote ${args.taskId}: ${args.note}` }] };
      },
    });

    const boundCtx = ctx(scope(['write']), {
      bindingContext: { taskId: 'task-A', threadId: 'thread-A', bindingId: 'bind-A' },
    });

    // Schema invalid -> rejected before handler
    await expectGatewayError(
      r.execute('wb_scoped_write', { taskId: 'task-A', note: 123 }, boundCtx),
      'INVALID_INPUT',
      'tool_args_schema_invalid',
    );
    expect(calls).toBe(0);

    // Cross-task attempt with spoofed callerScope in rawArgs -> FORBIDDEN, handler never runs
    await expectGatewayError(
      r.execute('wb_scoped_write', {
        taskId: 'task-B',
        note: 'hijack',
        callerScope: { principalId: 'attacker', scopes: ['*'] },
      }, boundCtx),
      'FORBIDDEN',
      'task_scope_mismatch',
    );
    await expectGatewayError(
      r.execute('wb_scoped_write', { taskId: 'task-A', threadId: 'thread-B', note: 'x' }, boundCtx),
      'FORBIDDEN',
      'thread_scope_mismatch',
    );
    expect(calls).toBe(0);

    // Correct bound args pass
    const ok = await r.execute('wb_scoped_write', { taskId: 'task-A', threadId: 'thread-A', note: 'legit' }, boundCtx);
    expect(ok.isError).toBeFalsy();
    expect(calls).toBe(1);

    // Local owner with local:all over UDS may address another task explicitly
    const owner = { principalId: 'local-owner', scopes: ['local:all', 'local:control'], kind: 'local-owner' as const, channelKind: 'uds-owner' as const };
    const okOwner = await r.execute('wb_scoped_write', { taskId: 'task-B', note: 'owner' }, ctx(owner, { bindingContext: { taskId: 'task-A' } }));
    expect(okOwner.isError).toBeFalsy();
  });
});

describe('ToolRegistry cancellation, AbortSignal propagation, timeout and progress', () => {
  it('propagates caller AbortSignal to handler ctx.signal and rejects with CANCELLED', async () => {
    const r = new ToolRegistry();
    const ac = new AbortController();
    let handlerSawAbort = false;
    let started = false;

    r.register({
      name: 'wb_slow',
      description: 'slow op',
      inputSchema: z.object({}),
      requiredScopes: [],
      destructive: false,
      handler: async (_args, c) => {
        started = true;
        await new Promise<void>((resolve) => {
          if (c.signal.aborted) return resolve();
          c.signal.addEventListener('abort', () => resolve(), { once: true });
        });
        handlerSawAbort = c.signal.aborted;
        return 'done';
      },
    });

    const p = r.execute('wb_slow', {}, ctx(scope(['read']), { signal: ac.signal }));
    await new Promise((res) => setTimeout(res, 15));
    expect(started).toBe(true);
    ac.abort();
    await expectGatewayError(p, 'CANCELLED');
    expect(handlerSawAbort).toBe(true);
  });

  it('rejects pre-aborted signal without invoking handler, and enforces per-tool timeoutMs', async () => {
    const r = new ToolRegistry();
    let invoked = 0;
    r.register({
      name: 'wb_timeout',
      description: 'times out',
      inputSchema: z.object({}),
      requiredScopes: [],
      destructive: false,
      timeoutMs: 25,
      handler: async (_args, c) => {
        invoked += 1;
        await new Promise<void>((resolve) => {
          if (c.signal.aborted) return resolve();
          c.signal.addEventListener('abort', () => resolve(), { once: true });
        });
        return 'should not return';
      },
    });

    const pre = new AbortController();
    pre.abort();
    await expectGatewayError(r.execute('wb_timeout', {}, ctx(scope([]), { signal: pre.signal })), 'CANCELLED');
    expect(invoked).toBe(0);

    await expectGatewayError(r.execute('wb_timeout', {}, ctx(scope([]))), 'TIMEOUT');
    expect(invoked).toBe(1);
  });

  it('delivers throttled/safe reportProgress callbacks without letting callback errors crash tools', async () => {
    const r = new ToolRegistry();
    r.register({
      name: 'wb_progress',
      description: 'reports progress',
      inputSchema: z.object({}),
      requiredScopes: [],
      destructive: false,
      handler: async (_args, c) => {
        c.reportProgress('halfway');
        c.reportProgress({ percent: 80 });
        return { text: 'finished', isError: false };
      },
    });
    const events: unknown[] = [];
    const res = await r.execute('wb_progress', {}, ctx(scope([]), {
      reportProgress: (p) => {
        events.push(p);
        throw new Error('ui gone');
      },
    }));
    expect(res.content).toEqual([{ type: 'text', text: 'finished' }]);
    expect(events).toEqual(['halfway', { percent: 80 }]);
  });
});

describe('ToolRegistry large output artifact spill and error hygiene', () => {
  it('spills oversized text output to artifactSink, returns ArtifactRef + truncated summary + sha256 and never drops non-text blocks', async () => {
    const sink = new InMemoryArtifactSink();
    const r = new ToolRegistry({ artifactSink: sink, maxInlineBytes: 16 * 1024, previewHeadBytes: 1024, previewTailBytes: 512 });
    const bigText = 'A'.repeat(50_000) + '\nMIDDLE\n' + 'B'.repeat(50_000);

    r.register({
      name: 'wb_big_output',
      description: 'big output',
      inputSchema: z.object({}),
      requiredScopes: [],
      destructive: false,
      handler: async () => ({
        content: [
          { type: 'text', text: bigText },
          { type: 'resource', uri: 'wb://artifact/extra', text: 'keep me' },
        ],
        structuredContent: { ok: true },
      }),
    });

    const res = await r.execute('wb_big_output', {}, ctx(scope([])));
    expect(res.truncated).toBe(true);
    expect(sink.puts).toBe(1);
    expect(res.sha256).toMatch(/^[0-9a-f]{64}$/);
    expect(res.artifacts).toHaveLength(1);
    const art = res.artifacts![0]!;
    expect(ArtifactRefSchema.safeParse(art).success).toBe(true);
    expect(art.sha256).toBe(res.sha256);
    expect(art.sizeBytes).toBe(Buffer.byteLength(bigText, 'utf8'));

    const fullTextBlock = res.content[0] as { type: 'text'; text: string };
    expect(fullTextBlock.type).toBe('text');
    expect(Buffer.byteLength(fullTextBlock.text, 'utf8')).toBeLessThanOrEqual(16 * 1024);
    expect(fullTextBlock.text).toContain(res.sha256!);
    expect(fullTextBlock.text).toContain('wb://artifact/');
    // Non-text block preserved
    expect(res.content.some((b) => b.type === 'resource' && b.uri === 'wb://artifact/extra')).toBe(true);

    // Full content readable back from CAS byte-for-byte
    const stored = sink.store.get(res.sha256!);
    expect(stored?.text).toBe(bigText);
    expect(res.structuredContent).toEqual({ ok: true });
  });

  it('truncates safely with sha256 even when artifactSink is not configured, and redacts secrets in handler exceptions', async () => {
    const r = new ToolRegistry({ maxInlineBytes: 2048 });
    r.register({
      name: 'wb_no_sink',
      description: 'd',
      inputSchema: z.object({}),
      requiredScopes: [],
      destructive: false,
      handler: async () => 'z'.repeat(20_000),
    });
    const res = await r.execute('wb_no_sink', {}, ctx(scope([])));
    expect(res.truncated).toBe(true);
    expect(res.sha256).toHaveLength(64);
    expect(Buffer.byteLength((res.content[0] as { text: string }).text, 'utf8')).toBeLessThan(2048);

    r.register({
      name: 'wb_throws_secret',
      description: 'throws secret',
      inputSchema: z.object({}),
      requiredScopes: [],
      destructive: false,
      handler: async () => {
        throw new Error('auth failed with key sk-abcdef1234567890 and token glpat-abcdef123456');
      },
    });
    const audits: ToolAuditRecord[] = [];
    const rAudit = new ToolRegistry({ audit: (a) => audits.push(a) });
    rAudit.register(r.get('wb_throws_secret')!);
    const errRes = await rAudit.execute('wb_throws_secret', {}, ctx(scope([]), { auditId: 'audit-1' }));
    expect(errRes.isError).toBe(true);
    const msg = (errRes.content[0] as { text: string }).text;
    expect(msg).not.toContain('sk-abcdef1234567890');
    expect(msg).not.toContain('glpat-abcdef123456');
    expect(msg).toContain('<redacted>');
    expect(audits).toHaveLength(1);
    expect(audits[0]).toMatchObject({ auditId: 'audit-1', toolName: 'wb_throws_secret', outcome: 'error', code: 'INTERNAL_ERROR' });
  });
});
