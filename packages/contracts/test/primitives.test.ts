import { describe, expect, it } from 'vitest';
import * as fc from 'fast-check';
import {
  ERROR_CODES,
  ERROR_CODE_LIST,
  ErrorCodeSchema,
  DomainErrorSchema,
  makeDomainError,
  isDomainError,
  toDomainError,
} from '../src/errors.js';
import { ok, err, isOk, isErr, mapResult } from '../src/result.js';
import { createManualClock, systemClock } from '../src/clock.js';
import {
  uuidv7,
  createIdGen,
  isUuid,
  isUuidV7,
  isFacadeSessionId,
  FacadeSessionIdSchema,
} from '../src/ids.js';
import { checkSchemaVersion, SCHEMA_VERSION, WIRE_VERSION } from '../src/version.js';

const EXPECTED_CODES = [
  'INVALID_INPUT', 'INVALID_PARAMS', 'METHOD_NOT_FOUND', 'NOT_FOUND',
  'INTERNAL_ERROR', 'TIMEOUT', 'CANCELLED', 'INFRA_ERROR',
  'WORKTREE_BUSY', 'SESSION_LEASED', 'SESSION_MOVED',
  'BUDGET_EXCEEDED', 'BUDGET_INSUFFICIENT', 'STALE_GENERATION',
  'UNKNOWN_OUTCOME', 'POLICY_DENIED', 'UNSUPPORTED_CAPABILITY',
  'IDEMPOTENCY_CONFLICT', 'VERSION_CONFLICT', 'GATE_ALREADY_RESOLVED',
  'FRAME_TOO_LARGE', 'PACK_UNAVAILABLE',
];

describe('errors & ERROR_CODES', () => {
  it('freezes exactly the 22 canonical error codes and validates each via Zod', () => {
    expect(ERROR_CODE_LIST).toHaveLength(22);
    expect([...ERROR_CODE_LIST].sort()).toEqual([...EXPECTED_CODES].sort());
    expect(Object.keys(ERROR_CODES)).toHaveLength(22);
    for (const code of ERROR_CODE_LIST) {
      expect(ErrorCodeSchema.safeParse(code).success).toBe(true);
      expect(ERROR_CODES[code]).toBe(code);
    }
    expect(ErrorCodeSchema.safeParse('SOME_MADE_UP_CODE').success).toBe(false);
  });

  it('DomainError round-trips through JSON preserving code/message/retryable and strips secrets/stack', () => {
    const original = makeDomainError(ERROR_CODES.SESSION_LEASED, 'session is currently leased', {
      reasonCode: 'controller_lease_busy',
      retryable: true,
      details: { holder: 'tern', fencingToken: 3, token: 'sk-secret-token-value' },
    });
    const roundTrip = JSON.parse(JSON.stringify(original));
    expect(DomainErrorSchema.parse(roundTrip)).toEqual(roundTrip);
    expect(roundTrip.code).toBe('SESSION_LEASED');
    expect(roundTrip.message).toBe('session is currently leased');
    expect(roundTrip.retryable).toBe(true);
    expect(roundTrip.reasonCode).toBe('controller_lease_busy');
    expect(roundTrip.details).not.toHaveProperty('token');

    const fromError = toDomainError(new Error('auth failed with sk-1234567890abcdefABCDEF and glpat-abcdefghijkl'));
    expect(fromError.code).toBe('INTERNAL_ERROR');
    expect(fromError.message).not.toContain('sk-1234567890abcdef');
    expect(fromError.message).not.toContain('glpat-');
    expect(JSON.stringify(fromError)).not.toContain('stack');
    expect(isDomainError(fromError)).toBe(true);
  });

  it('sanitizes local user paths out of DomainError message', () => {
    const e = makeDomainError('INFRA_ERROR', 'ENOENT at /Users/alice/SecretProject/file.ts');
    expect(e.message).not.toContain('/Users/alice');
  });
});

describe('Result helpers', () => {
  it('constructs and narrows discriminated union', () => {
    const r = ok(42);
    const e = err(makeDomainError(ERROR_CODES.NOT_FOUND, 'missing'));
    expect(isOk(r)).toBe(true);
    expect(isErr(e)).toBe(true);
    expect(mapResult(r, (x) => x * 2)).toEqual({ ok: true, value: 84 });
    expect(isErr(mapResult(e, (x) => x))).toBe(true);
  });
});

describe('Clock & IDs', () => {
  it('manual clock advances deterministically; system clock returns epoch ms', () => {
    const c = createManualClock(1000);
    expect(c.now()).toBe(1000);
    c.advance(250);
    expect(c.now()).toBe(1250);
    c.set(50);
    expect(c.now()).toBe(50);
    expect(Number.isInteger(systemClock.now())).toBe(true);
  });

  it('generates unique, strictly sortable UUIDv7 IDs without colons even within a fixed ms', () => {
    const fixed = createManualClock(1_700_000_000_000);
    const idGen = createIdGen(fixed);
    const ids: string[] = [];
    for (let i = 0; i < 2000; i++) ids.push(idGen.next('task'));
    expect(new Set(ids).size).toBe(2000);
    const sorted = [...ids].sort();
    expect(sorted).toEqual(ids);
    for (const id of ids) {
      expect(id).not.toContain(':');
      expect(id.startsWith('task_')).toBe(true);
      const bare = id.slice('task_'.length);
      expect(isUuid(bare)).toBe(true);
      expect(isUuidV7(bare)).toBe(true);
    }
    const u = uuidv7();
    expect(isFacadeSessionId(u)).toBe(true);
    expect(FacadeSessionIdSchema.safeParse(u).success).toBe(true);
    expect(FacadeSessionIdSchema.safeParse('thread:1234').success).toBe(false);
  });

  it('id generation property test: arbitrary timestamps produce valid UUIDv7', () => {
    fc.assert(
      fc.property(fc.integer({ min: 0, max: 4102444800000 }), (ms) => {
        const id = uuidv7(ms);
        return isUuidV7(id) && !id.includes(':');
      }),
      { numRuns: 200 }
    );
  });
});

describe('version contract', () => {
  it('recognizes newer schemaVersion as requiring upgrade instead of silently parsing', () => {
    expect(SCHEMA_VERSION).toBe(1);
    expect(WIRE_VERSION).toBe(1);
    expect(checkSchemaVersion(1).supported).toBe(true);
    expect(checkSchemaVersion(99).supported).toBe(false);
    expect(checkSchemaVersion(1.5).supported).toBe(false);
    expect(checkSchemaVersion(0).supported).toBe(false);
  });
});
