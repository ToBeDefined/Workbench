import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { fileURLToPath } from 'node:url';
import { afterEach, describe, expect, it } from 'vitest';
import * as fc from 'fast-check';
import { isDeepStrictEqual } from 'node:util';
import { evaluateGates } from '../src/gate-evaluator.js';
import { checkProtectedVerificationPaths, detectAssertionWeakening } from '../src/anti-cheat.js';
import { classifyFailure } from '../src/failure-classify.js';
import { EvidenceRepo } from '../src/evidence-repo.js';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const MIGRATIONS_DIR = path.resolve(HERE, '..', '..', 'storage', 'migrations');
const dirs: string[] = [];
const dbs: DatabaseSync[] = [];

afterEach(() => {
  while (dbs.length) { try { dbs.pop()!.close(); } catch { /* closed */ } }
  const tmpReal = fs.realpathSync(os.tmpdir());
  while (dirs.length) {
    const d = dirs.pop()!;
    if (!fs.existsSync(d)) continue;
    const real = fs.realpathSync(d);
    if (real.startsWith(tmpReal + path.sep) && path.basename(real).startsWith('wb-evd-')) fs.rmSync(real, { recursive: true, force: true });
  }
});

function makeDb(): DatabaseSync {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-evd-'));
  dirs.push(dir);
  const db = new DatabaseSync(path.join(dir, 'ev.db'));
  db.exec('PRAGMA foreign_keys = ON;');
  db.exec(fs.readFileSync(path.join(MIGRATIONS_DIR, '001_core.sql'), 'utf8'));
  db.exec(fs.readFileSync(path.join(MIGRATIONS_DIR, '003_workflow_verification.sql'), 'utf8'));
  db.prepare('INSERT OR IGNORE INTO tasks (id, title, objective, status, autonomy_profile, budget_json, spec_json, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?,?)').run('task-x', 'fixture', 'obj', 'running', 'std', '{}', '{}', 1, 1);
  db.prepare('INSERT OR IGNORE INTO work_units (id, task_id, title, kind, status, depends_on_json, spec_json, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?,?)').run('wu-1', 'task-x', 'wu1', 'task', 'running', '[]', '{}', 1, 1);
  dbs.push(db);
  return db;
}

describe('evaluateGates deterministic gate formula', () => {
  it('rejects stale treeHash pass evidence under new currentTreeHash and reports staleEvidenceIds', () => {
    const r = evaluateGates({
      requiredGateIds: ['g-unit', 'g-ui'],
      currentTreeHash: 'tree-NEW',
      evidences: [
        { id: 'e1', gateId: 'g-unit', verdict: 'pass', treeHash: 'tree-OLD', createdAt: 100 },
        { id: 'e2', gateId: 'g-ui', verdict: 'pass', treeHash: 'tree-NEW', createdAt: 120 },
      ],
      blockingFindingsCount: 0,
    });
    expect(r.pass).toBe(false);
    expect(r.verdict).not.toBe('pass');
    expect(r.staleEvidenceIds).toContain('e1');
    expect(r.unmet.some((u) => u.gateId === 'g-unit' && u.reason === 'stale_tree_hash')).toBe(true);
    expect(r.unmet.some((u) => u.gateId === 'g-ui')).toBe(false);
  });

  it('fails when currentTreeHashRecheck differs from currentTreeHash and when blocking findings exist', () => {
    const base = {
      requiredGateIds: ['g1'],
      currentTreeHash: 'T1',
      evidences: [{ id: 'p1', gateId: 'g1', verdict: 'pass', treeHash: 'T1', createdAt: 10 }],
      blockingFindingsCount: 0,
    };
    expect(evaluateGates(base).pass).toBe(true);
    expect(evaluateGates({ ...base, currentTreeHashRecheck: 'T2' }).pass).toBe(false);
    expect(evaluateGates({ ...base, currentTreeHashRecheck: 'T2' }).unmet.length).toBeGreaterThan(0);
    expect(evaluateGates({ ...base, blockingFindingsCount: 2 }).pass).toBe(false);
  });

  it('default originalFailureSeen=true is not a clean pass unless gate policy explicitly allows flaky pass', () => {
    const input = {
      requiredGateIds: ['g1'],
      currentTreeHash: 'T1',
      evidences: [{ id: 'flaky1', gateId: 'g1', verdict: 'pass', treeHash: 'T1', originalFailureSeen: true, createdAt: 10 }],
      blockingFindingsCount: 0,
    };
    expect(evaluateGates(input).pass).toBe(false);
    expect(evaluateGates({ ...input, policy: { gates: { g1: { allowFlakyPass: true } } } }).pass).toBe(true);
    expect(evaluateGates({ ...input, policy: { gates: [{ gateId: 'g1', allowFlakyPass: true }] } }).pass).toBe(true);
    expect(evaluateGates({ ...input, policy: { allowFlakyPass: true } }).pass).toBe(false);
  });

  it('picks deterministic latest evidence per gate independent of array order (fast-check permutation invariance)', async () => {
    const evArb = fc.record({
      id: fc.uuid(),
      gateId: fc.constantFrom('g1', 'g2', 'g3'),
      verdict: fc.constantFrom('pass', 'fail', 'inconclusive'),
      treeHash: fc.constantFrom('T1', 'T2', 'T3'),
      originalFailureSeen: fc.boolean(),
      createdAt: fc.integer({ min: 1, max: 50 }),
      expiresAt: fc.constantFrom(undefined, 10, 50, 100),
    });

    await fc.assert(
      fc.property(
        fc.array(evArb, { minLength: 0, maxLength: 35 }),
        fc.array(fc.constantFrom('g1', 'g2', 'g3'), { minLength: 0, maxLength: 5 }),
        fc.integer({ min: 1, max: 100 }),
        fc.boolean(),
        (evs, req, now, allowFlaky) => {
          const baseInput = {
            requiredGateIds: req,
            currentTreeHash: 'T1',
            currentTreeHashRecheck: 'T1',
            evidences: evs,
            blockingFindingsCount: 0,
            policy: { allowFlakyPass: allowFlaky },
            now,
          };
          const baseline = evaluateGates(baseInput);
          const reversed = evaluateGates({ ...baseInput, evidences: [...evs].reverse() });
          const shuffled = [...evs].sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
          const sorted = evaluateGates({ ...baseInput, evidences: shuffled });
          return isDeepStrictEqual(baseline, reversed) && isDeepStrictEqual(baseline, sorted);
        },
      ),
      { numRuns: 200 },
    );
  });

  it('concurrent evaluateGates invocations return identical results per identical input', async () => {
    const configs = [0, 1, 2, 3].map((c) => ({
      requiredGateIds: ['g2', 'g1'],
      currentTreeHash: 'T1',
      currentTreeHashRecheck: c % 2 === 0 ? 'T1' : 'T2',
      evidences: [
        { id: 'e2', gateId: 'g2', verdict: 'pass', treeHash: 'T1', createdAt: 5 },
        { id: 'e1', gateId: 'g1', verdict: 'pass', treeHash: 'T1', createdAt: 9, originalFailureSeen: c === 3 },
      ],
      blockingFindingsCount: c === 2 ? 1 : 0,
      policy: { allowFlakyPass: false },
      now: 50,
    }));
    const baselines = configs.map((cfg) => evaluateGates(cfg));
    const indices = Array.from({ length: 200 }, (_, i) => (i * 7 + 3) % 4);
    const results = await Promise.all(
      indices.map((ci) => Promise.resolve().then(() => evaluateGates(configs[ci]))),
    );
    for (let i = 0; i < results.length; i++) {
      expect(results[i]).toEqual(baselines[indices[i]]);
    }
  });
});

describe('checkProtectedVerificationPaths & assertion weakening anti-cheat', () => {
  it('flags protected test file modified without authorized mutation id, honors allowlist mutation ids', () => {
    const res = checkProtectedVerificationPaths(
      [{ path: 'Sources/App/__tests__/Feature.test.ts', status: 'modified', mutationId: 'unapproved-1' }],
      ['**/__tests__/**', '**/*.test.ts'],
      ['approved-mut-1'],
    );
    expect(res.tampered).toBe(true);
    expect(res.unauthorizedPaths).toContain('Sources/App/__tests__/Feature.test.ts');

    const ok = checkProtectedVerificationPaths(
      [{ path: 'Sources/App/__tests__/Feature.test.ts', status: 'modified', mutationId: 'approved-mut-1' }],
      ['**/__tests__/**', '**/*.test.ts'],
      ['approved-mut-1'],
    );
    expect(ok.tampered).toBe(false);

    const deleted = checkProtectedVerificationPaths(['Tests/FeatureTests.swift'], ['*Tests.swift'], []);
    expect(deleted.tampered).toBe(true);
  });

  it('flags changing expect into tautological true in test diff patch even with path entry', () => {
    const patch = [
      '--- a/ToyTests/ToggleTests.swift',
      '+++ b/ToyTests/ToggleTests.swift',
      '-        XCTAssertEqual(store.value, true)',
      '+        XCTAssertTrue(true)',
      '-        expect(counter.value).toBe(1)',
      '+        expect(true).toBe(true)',
    ].join('\n');

    const res = checkProtectedVerificationPaths(
      [{ path: 'ToyTests/ToggleTests.swift', status: 'modified', mutationId: 'evil-mut', patch }],
      ['*Tests.swift'],
      ['evil-mut'], // Even if attacker got path authorized, assertion weakening still trips anti-cheat!
    );
    expect(res.tampered).toBe(true);
    expect(res.reason).toMatch(/weakening|tampered/);
    expect(detectAssertionWeakening(patch).length).toBeGreaterThan(0);

    // Pure protected path check without explicit allow also fails.
    const plain = checkProtectedVerificationPaths(['ToyTests/ToggleTests.swift'], ['*Tests.swift'], []);
    expect(plain.tampered).toBe(true);
  });
});

describe('classifyFailure three-way rules with rule id and evidence excerpt', () => {
  it('classifies simulator offline / XPC / boot timeout as infrastructure_error and assertion/crash as product_fail', () => {
    const offline = classifyFailure({ stderr: 'CoreSimulatorService simulator unavailable: Simulator device offline (simctl error)' });
    expect(offline.category).toBe('infrastructure_error');
    expect(offline.category).not.toBe('product_fail');
    expect(offline.reasonCode.length).toBeGreaterThan(0);
    expect(offline.matchedRule.length).toBeGreaterThan(0);
    expect(offline.evidenceExcerpt.length).toBeGreaterThan(0);

    expect(classifyFailure('Simulator boot timed out after 120s waiting for bootstatus').category).toBe('infrastructure_error');
    expect(classifyFailure('NSXPCConnection: connection to com.apple.CoreSimulator interrupted; XPC connection invalid').category).toBe('infrastructure_error');

    expect(classifyFailure('XCTAssertEqual failed: ("WRONG") is not equal to ("DETAIL_OK")').category).toBe('product_fail');
    expect(classifyFailure('java.lang.AssertionError: expected:<true> but was:<false>').category).toBe('product_fail');
    expect(classifyFailure({ crashDetected: true, isAppCodeCrash: true, exceptionType: 'EXC_CRASH', signal: 'SIGABRT', message: 'app crashed in ToyToggleStore' }).category).toBe('product_fail');

    expect(classifyFailure('some completely unknown failure without markers').category).toBe('inconclusive');
    // Ambiguous non-boot timeout -> inconclusive rather than guessing.
    expect(classifyFailure({ message: 'operation timed out waiting for callback', timedOut: true }).category).toBe('inconclusive');
  });
});

describe('EvidenceRepo persistence & GC artifact_links same-transaction rule', () => {
  it('stores evidence, queries latest by (workUnit, gateId, treeHash), marks stale by treeHash and links real CAS sha in same tx', () => {
    const db = makeDb();
    const now = 1_700_000_000_000;
    const sha = 'a'.repeat(64);
    db.prepare('INSERT INTO artifacts (sha256, bytes, mime_type, rel_path, created_at) VALUES (?,?,?,?,?)').run(sha, 123, 'image/png', 'artifacts/aa/' + sha, now);

    const repo = new EvidenceRepo(db, { now: () => now });
    repo.saveEvidence({
      id: 'ev-old',
      taskId: 'task-x',
      workUnitId: 'wu-1',
      gateId: 'g-ui',
      kind: 'ui_test',
      verdict: 'pass',
      treeHash: 'tree-OLD',
      createdAt: now - 100,
      artifacts: [{ sha256: sha, sizeBytes: 123 }],
    });
    repo.saveEvidence({
      id: 'ev-new',
      taskId: 'task-x',
      workUnitId: 'wu-1',
      gateId: 'g-ui',
      kind: 'ui_test',
      verdict: 'pass',
      treeHash: 'tree-NEW',
      createdAt: now,
    });

    const stale = repo.findLatest({ workUnitId: 'wu-1', gateId: 'g-ui', currentTreeHash: 'tree-OLD' });
    // Latest createdAt is ev-new (tree-NEW), so under currentTreeHash=tree-OLD latest is stale.
    expect(stale.evidence?.id).toBe('ev-new');
    expect(stale.stale).toBe(true);
    expect(stale.matchesCurrentTree).toBe(false);

    const freshMatch = repo.findLatest({ workUnitId: 'wu-1', gateId: 'g-ui', currentTreeHash: 'tree-NEW' });
    expect(freshMatch.evidence?.id).toBe('ev-new');
    expect(freshMatch.stale).toBe(false);
    expect(freshMatch.matchesCurrentTree).toBe(true);

    // Old evidence linked CAS sha in same transaction; link row exists for ev-old.
    const linkCount = db.prepare("SELECT count(*) AS c FROM artifact_links WHERE owner_kind = 'evidence' AND owner_id = 'ev-old' AND sha256 = ?").get(sha) as { c: number };
    expect(linkCount.c).toBe(1);
    // task_id FK kept task-x intact.
    expect(repo.findById('ev-new')?.taskId).toBe('task-x');

    // evaluateGates consuming repo.listByTask outputs directly for currentTreeHash.
    const gateRes = evaluateGates({
      requiredGateIds: ['g-ui'],
      currentTreeHash: 'tree-NEW',
      evidences: repo.listByTask('task-x', { gateId: 'g-ui' }),
      blockingFindingsCount: 0,
    });
    expect(gateRes.pass).toBe(true);

    repo.deleteEvidenceInTx('ev-old');
    expect((db.prepare("SELECT count(*) AS c FROM artifact_links WHERE owner_kind='evidence' AND owner_id='ev-old'").get() as { c: number }).c).toBe(0);
    expect(db.prepare('PRAGMA foreign_key_check').all()).toEqual([]);
  });
});
