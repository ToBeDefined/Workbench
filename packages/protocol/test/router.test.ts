import { describe, expect, it } from 'vitest';
import { z } from 'zod';
import type { ControlMethodSpec, ControlRouter } from '@wb/contracts/control/core';
import { ERROR_CODES, makeDomainError } from '@wb/contracts/errors';
import { RpcRouter } from '../src/router.js';

function specOf(name: string, scope = 'local:control', kind: 'query' | 'command' | 'subscription' = 'query'): ControlMethodSpec {
  return {
    name,
    request: z.object({ a: z.number().int() }).strict(),
    response: z.object({ sum: z.number() }).strict(),
    requiredScope: scope,
    kind,
  };
}

describe('RpcRouter', () => {
  it('returns INVALID_PARAMS (not a raw throw) for invalid handler params', async () => {
    const router = new RpcRouter();
    let called = false;
    router.register(specOf('calc.double'), (req: { a: number }) => {
      called = true;
      return { sum: req.a * 2 };
    });

    const res = await router.handleRequest('r1', 'calc.double', { a: 'not-a-number', extra: 1 }, {
      callerScope: { principalId: 'u1', scopes: ['local:control'] },
    });
    expect('error' in res).toBe(true);
    if ('error' in res) {
      expect(res.error.code).toBe(-32602);
      expect(res.error.data.domainCode).toBe('INVALID_PARAMS');
    }
    expect(called).toBe(false);

    await expect(router.dispatch('calc.double', { a: 'bad' }, { callerScope: { principalId: 'u1', scopes: ['local:control'] } })).rejects.toMatchObject({
      code: ERROR_CODES.INVALID_PARAMS,
    });
  });

  it('enforces requiredScope against connection-injected CallerScope and rejects missing scope', async () => {
    const router = new RpcRouter();
    router.register(specOf('admin.action', 'local:control'), (req: { a: number }) => ({ sum: req.a }));

    const denied = await router.handleRequest('r2', 'admin.action', { a: 1 }, { callerScope: { principalId: 'u2', scopes: ['gate:read'] } });
    expect('error' in denied && denied.error.data.domainCode === ERROR_CODES.POLICY_DENIED).toBe(true);

    const noScope = await router.handleRequest('r3', 'admin.action', { a: 1 }, {});
    expect('error' in noScope && noScope.error.data.domainCode === ERROR_CODES.POLICY_DENIED).toBe(true);

    const ok = await router.handleRequest('r4', 'admin.action', { a: 5 }, { callerScope: { principalId: 'u1', scopes: ['local:control'] } });
    expect(ok).toEqual({ jsonrpc: '2.0', id: 'r4', result: { sum: 5 } });
  });

  it('maps DomainError and unknown errors to JSON-RPC errors and validates response schema', async () => {
    const router = new RpcRouter();
    router.register(specOf('domain.busy'), () => {
      throw makeDomainError(ERROR_CODES.WORKTREE_BUSY, 'worktree locked by task-2', { retryable: true });
    });
    router.register(specOf('domain.crash'), () => {
      throw new Error('unexpected crash with sk-token12345678');
    });
    router.register(
      { ...specOf('domain.badRes'), response: z.object({ sum: z.number() }).strict() },
      () => ({ sum: 'wrong-type' })
    );

    const busy = await router.handleRequest(1, 'domain.busy', { a: 1 }, { callerScope: { principalId: 'u', scopes: ['local:control'] } });
    expect('error' in busy && busy.error.code === -32000 && busy.error.data.domainCode === 'WORKTREE_BUSY' && busy.error.data.retryable === true).toBe(true);

    const crash = await router.handleRequest(2, 'domain.crash', { a: 1 }, { callerScope: { principalId: 'u', scopes: ['local:control'] } });
    expect('error' in crash && crash.error.code === -32603 && crash.error.data.domainCode === 'INTERNAL_ERROR').toBe(true);
    expect('error' in crash && crash.error.message.includes('sk-token')).toBe(false);

    const badRes = await router.handleRequest(3, 'domain.badRes', { a: 1 }, { callerScope: { principalId: 'u', scopes: ['local:control'] } });
    expect('error' in badRes && badRes.error.data.domainCode === 'INTERNAL_ERROR').toBe(true);

    const nf = await router.handleRequest(4, 'nonexistent.method', {}, { callerScope: { principalId: 'u', scopes: ['local:control'] } });
    expect('error' in nf && nf.error.code === -32601 && nf.error.data.domainCode === 'METHOD_NOT_FOUND').toBe(true);
  });

  it('rejects duplicate registration and exposes sorted methods matching ControlRouter shape', () => {
    const router = new RpcRouter();
    expect(router instanceof (Object as unknown as new () => object)).toBe(true);
    const asControlRouter: ControlRouter = router;
    router.register(specOf('b.method'), () => ({ sum: 1 }));
    router.register(specOf('a.method'), () => ({ sum: 1 }));
    expect(() => router.register(specOf('a.method'), () => ({ sum: 2 }))).toThrow(/Duplicate/);
    expect(asControlRouter.methods()).toEqual(['a.method', 'b.method']);
  });

  it('validate subscription frames against spec.response', async () => {
    const router = new RpcRouter();
    router.register(specOf('sub.nums', 'local:read', 'subscription'), async function* () {
      yield { sum: 1 };
      yield { bad: true };
    });
    const seen: unknown[] = [];
    let failed = false;
    try {
      for await (const item of router.subscribe('sub.nums', { a: 1 }, { callerScope: { principalId: 'u', scopes: ['local:read'] } })) {
        seen.push(item);
      }
    } catch {
      failed = true;
    }
    expect(seen).toEqual([{ sum: 1 }]);
    expect(failed).toBe(true);
  });
});
