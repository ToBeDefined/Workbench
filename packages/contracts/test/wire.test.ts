import { describe, expect, it } from 'vitest';
import { z } from 'zod';
import {
  WireEnvelopeSchema,
  decodeWireEnvelope,
  toRpcError,
  wireCmdEnvelope,
  JSON_RPC_CODES,
} from '../src/wire.js';
import {
  WEB_API_ROUTES,
  coreControlSpecs,
  systemHealthSpec,
  type ControlMethodSpec,
} from '../src/control/core.js';
import {
  composeControlSpecs,
  assertRegistryMatchesRouterMethods,
  registry,
} from '../src/control/registry.js';
import { ERROR_CODES, makeDomainError } from '../src/errors.js';

describe('WireEnvelope schema', () => {
  it('accepts valid envelopes of all 6 types', () => {
    for (const type of ['cmd', 'res', 'evt', 'ack', 'ping', 'pong'] as const) {
      const e = {
        v: 1,
        connectionId: 'conn-1',
        epoch: 'ep-1',
        seq: 0,
        type,
        body: {},
        ...(type === 'cmd' ? { id: 'req-1', method: 'system.health' } : {}),
      };
      expect(WireEnvelopeSchema.safeParse(e).success).toBe(true);
      expect(decodeWireEnvelope(e).ok).toBe(true);
    }
  });

  it('rejects unknown type, non-integer or negative seq, overlong method names and cmd without method', () => {
    const base = { v: 1, connectionId: 'c1', epoch: 'e1', seq: 1, type: 'cmd', method: 'task.list', id: '1', body: {} };
    expect(WireEnvelopeSchema.safeParse({ ...base, type: 'bogus' }).success).toBe(false);
    expect(WireEnvelopeSchema.safeParse({ ...base, seq: 1.5 }).success).toBe(false);
    expect(WireEnvelopeSchema.safeParse({ ...base, seq: -1 }).success).toBe(false);
    expect(WireEnvelopeSchema.safeParse({ ...base, method: 'a'.repeat(200) }).success).toBe(false);
    expect(WireEnvelopeSchema.safeParse({ ...base, method: undefined }).success).toBe(false);
    expect(WireEnvelopeSchema.safeParse({ ...base, extraField: 1 }).success).toBe(false);
    const built = wireCmdEnvelope({ connectionId: 'c1', epoch: 'e1', seq: 2, id: 'r2', method: 'task.get', body: { taskId: 't1' } });
    expect(built.method).toBe('task.get');
  });
});

describe('composeControlSpecs & registry', () => {
  it('merges non-overlapping groups from array or named record and reports duplicates', () => {
    const extra: Record<string, ControlMethodSpec> = {
      'extra.echo': {
        name: 'extra.echo',
        request: z.object({ s: z.string() }).strict(),
        response: z.object({ s: z.string() }).strict(),
        requiredScope: 'local:read',
        kind: 'query',
      },
    };
    const r1 = composeControlSpecs([coreControlSpecs, extra]);
    expect(r1.has('system.health')).toBe(true);
    expect(r1.has('extra.echo')).toBe(true);
    expect(r1.methods()).toEqual([...r1.methods()].sort());
    const r2 = composeControlSpecs({ core: coreControlSpecs, extra });
    expect(r2.methods()).toEqual(r1.methods());

    expect(() => composeControlSpecs([coreControlSpecs, { 'system.health': { ...extra['extra.echo'], name: 'system.health' } }])).toThrow(/Duplicate control method/);
  });

  it('assertRegistryMatchesRouterMethods detects drift in both directions', () => {
    expect(() => assertRegistryMatchesRouterMethods(registry, registry.methods())).not.toThrow();
    expect(() => assertRegistryMatchesRouterMethods(registry, registry.methods().slice(1))).toThrow(/do not match registry/);
    expect(() => assertRegistryMatchesRouterMethods(registry, [...registry.methods(), 'rogue.method'])).toThrow(/rogue\.method/);
  });
});

describe('WEB_API_ROUTES & coreControlSpecs & JSON-RPC mapping', () => {
  it('WEB_API_ROUTES values all match METHOD /api/v1/... format with unique METHOD+path pairs', () => {
    const values = Object.values(WEB_API_ROUTES);
    const routes = new Set<string>();
    for (const v of values) {
      expect(v).toMatch(/^(GET|POST|PUT|PATCH|DELETE) \/api\/v1\/[a-zA-Z0-9/:_-]+$/);
      routes.add(v);
    }
    expect(routes.size).toBe(values.length);
    expect(Object.keys(WEB_API_ROUTES)).toHaveLength(7);
  });

  it('every core spec name is a valid dotted method and matches requiredScope non-empty', () => {
    expect(coreControlSpecs['system.health']).toBe(systemHealthSpec);
    for (const [k, spec] of Object.entries(coreControlSpecs)) {
      expect(k).toBe(spec.name);
      expect(spec.name).toMatch(/^[a-z][a-zA-Z0-9]*(\.[a-zA-Z0-9]+)+$/);
      expect(spec.requiredScope.length).toBeGreaterThan(0);
    }
  });

  it('toRpcError maps ZodError -> -32602 INVALID_INPUT, DomainError -> domainCode, unknown -> -32603 INTERNAL_ERROR', () => {
    const zerr = z.object({ a: z.string() }).safeParse({ a: 1 });
    expect(zerr.success).toBe(false);
    if (!zerr.success) {
      const r = toRpcError(zerr.error);
      expect(r.code).toBe(JSON_RPC_CODES.INVALID_PARAMS);
      expect(r.data.domainCode).toBe(ERROR_CODES.INVALID_INPUT);
    }
    const de = toRpcError(makeDomainError(ERROR_CODES.WORKTREE_BUSY, 'busy', { retryable: true }));
    expect(de.code).toBe(-32000);
    expect(de.data.domainCode).toBe('WORKTREE_BUSY');
    expect(de.data.retryable).toBe(true);
    const unk = toRpcError(new Error('boom at /Users/secret/path'));
    expect(unk.code).toBe(-32603);
    expect(unk.data.domainCode).toBe('INTERNAL_ERROR');
    expect(unk.message).not.toContain('/Users/secret');
  });
});
