import { describe, expect, it } from 'vitest';
import {
  PoolOwnershipSchema,
  PoolSlotStateSchema,
  PoolCleanupPolicySchema,
  PoolSelectorSchema,
  PoolSlotSchema,
  BootstrapSpecSchema,
  MutexResourceKindSchema,
  ResourceLeaseRequestSchema,
  ResourceLeaseSchema,
  POOL_REASON_CODES,
  POOL_REASON_CODE_DOMAIN_CODE,
  poolDomainError,
} from '../src/pool.js';
import { ERROR_CODE_LIST } from '../src/errors.js';

const baseSlot = {
  id: 'slot_1',
  poolId: 'pool_1',
  runnerId: 'runner_local',
  canonicalPath: '/tmp/FutuClient1',
  displayName: 'FutuClient1',
  ownership: 'dedicated',
  state: 'available',
  enabled: true,
  drainAfterRelease: false,
  fencingGeneration: 1,
  tags: ['ios'],
  modules: ['base'],
  baseline: { repos: [{ repoId: 'r1', relPath: '.', headSha: 'abcdef1', treeHash: 'abcdef1' }], capturedAt: 100 },
};

describe('Pool contracts', () => {
  it('PoolSelector defaults ownership to dedicated and maxWaitMs=0', () => {
    const sel = PoolSelectorSchema.parse({});
    expect(sel.ownership).toBe('dedicated');
    expect(sel.maxWaitMs).toBe(0);
    expect(PoolSelectorSchema.safeParse({ ownership: 'invalid', unknownField: 1 }).success).toBe(false);
  });

  it('PoolSlotState 7 states round-trip and PoolCleanupPolicy 3 values pass', () => {
    const states = ['admission_pending', 'available', 'reserved', 'active', 'releasing', 'quarantined', 'disabled'];
    expect(states).toHaveLength(7);
    for (const s of states) {
      expect(PoolSlotStateSchema.parse(s)).toBe(s);
      expect(PoolOwnershipSchema.safeParse('dedicated').success).toBe(true);
    }
    for (const p of ['bundle-and-restore', 'keep-branch', 'retain']) expect(PoolCleanupPolicySchema.parse(p)).toBe(p);

    expect(PoolSlotSchema.safeParse(baseSlot).success).toBe(true);
    expect(PoolSlotSchema.safeParse({ ...baseSlot, enabled: false }).success).toBe(false);
    expect(PoolSlotSchema.safeParse({ ...baseSlot, state: 'quarantined', enabled: true }).success).toBe(false);
    expect(PoolSlotSchema.safeParse({ ...baseSlot, canonicalPath: 'relative/path' }).success).toBe(false);
  });

  it('BootstrapSpec script rejects .. cwd, empty argv, bad sha256 and shell -c wrapping', () => {
    const goodScript = { kind: 'script', argv: ['./scripts/bootstrap.sh', '--clean'], timeoutMs: 900_000, cwdRelPath: '.' };
    expect(BootstrapSpecSchema.safeParse(goodScript).success).toBe(true);
    expect(BootstrapSpecSchema.safeParse({ ...goodScript, cwdRelPath: '../other' }).success).toBe(false);
    expect(BootstrapSpecSchema.safeParse({ ...goodScript, cwdRelPath: '/abs' }).success).toBe(false);
    expect(BootstrapSpecSchema.safeParse({ ...goodScript, argv: [] }).success).toBe(false);
    expect(BootstrapSpecSchema.safeParse({ ...goodScript, sha256: 'abc' }).success).toBe(false);
    expect(BootstrapSpecSchema.safeParse({ ...goodScript, sha256: 'a'.repeat(64) }).success).toBe(true);
    expect(BootstrapSpecSchema.safeParse({ ...goodScript, argv: ['sh', '-c', 'echo a && rm -rf b'] }).success).toBe(false);
    expect(BootstrapSpecSchema.safeParse({ ...goodScript, argv: ['/bin/bash', '-c', 'ls'] }).success).toBe(false);

    expect(BootstrapSpecSchema.safeParse({ kind: 'ftc', scope: 'selector' }).success).toBe(true);
  });

  it('ResourceLease & kind requirements and reasonCode mapping only uses ERROR_CODES', () => {
    for (const k of ['dir-slot', 'project-root', 'in-place', 'path-overlap', 'git-common-meta', 'ftc-user-config', 'ftc-cli-latest', 'build-permit', 'custom']) {
      expect(MutexResourceKindSchema.parse(k)).toBe(k);
    }
    expect(ResourceLeaseRequestSchema.safeParse({ resourceKey: '/a', kind: 'dir-slot' }).success).toBe(false);
    expect(ResourceLeaseRequestSchema.safeParse({ resourceKey: '/a', kind: 'dir-slot', canonicalPath: '/real/a' }).success).toBe(true);

    const lease = ResourceLeaseSchema.parse({
      id: 'rl1',
      resourceKey: '/real/a',
      kind: 'dir-slot',
      runnerId: 'r1',
      ownerTaskId: 't1',
      fencingToken: 1,
      state: 'held',
      acquiredAt: 1,
      heartbeatAt: 1,
    });
    expect(lease.state).toBe('held');

    for (const code of Object.values(POOL_REASON_CODES)) {
      const mapped = POOL_REASON_CODE_DOMAIN_CODE[code];
      expect(ERROR_CODE_LIST).toContain(mapped);
      const de = poolDomainError(code, 'sample');
      expect(ERROR_CODE_LIST).toContain(de.code);
      expect(de.reasonCode).toBe(code);
    }
  });
});
