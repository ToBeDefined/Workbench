import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { afterEach, describe, expect, it } from 'vitest';
import { openDatabase, closeDatabase } from '@wb/storage/db';
import { runMigrations } from '@wb/storage/migrate';
import { ContextStore } from '../src/store.js';
import { ContextRecordsRepo } from '../src/records-repo.js';
import { redactContextSecrets, type Provenance } from '../src/blocks.js';

const tmpDirs: string[] = [];
const dbs: DatabaseSync[] = [];

afterEach(() => {
  while (dbs.length) {
    try { closeDatabase(dbs.pop()!); } catch {}
  }
  while (tmpDirs.length) {
    try { fs.rmSync(tmpDirs.pop()!, { recursive: true, force: true }); } catch {}
  }
});

function makeDb(): DatabaseSync {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-ctx-store-'));
  tmpDirs.push(dir);
  const db = openDatabase(path.join(dir, 'ctx.db'));
  runMigrations(db, { upToVersion: 2 });
  dbs.push(db);
  return db;
}

const prov = (authorKind: Provenance['authorKind'] = 'agent'): Provenance => ({
  authorKind,
  threadId: 'thr_ctx_1',
  bindingId: 'bind_1',
  sourceEventSeq: 12,
});

describe('ContextStore controlled versioned blocks (002_context.sql)', () => {
  it('migration 002 creates 4 context tables idempotently with expected indexes and FK to threads only', () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-ctx-mig-'));
    tmpDirs.push(dir);
    const db = openDatabase(path.join(dir, 'm.db'));
    dbs.push(db);
    const r1 = runMigrations(db);
    expect(r1.appliedVersions).toContain(2);
    const r2 = runMigrations(db);
    expect(r2.appliedVersions).toEqual([]);
    const tables = (db.prepare("SELECT name FROM sqlite_master WHERE type='table' AND name IN ('context_blocks','adr_records','hypothesis_records','artifact_annotations') ORDER BY name").all() as Array<{ name: string }>).map((t) => t.name);
    expect(tables).toEqual(['adr_records', 'artifact_annotations', 'context_blocks', 'hypothesis_records']);
    expect((db.prepare('PRAGMA integrity_check').get() as { integrity_check: string }).integrity_check).toBe('ok');
    expect(db.prepare('PRAGMA foreign_key_check').all()).toEqual([]);
    // FK graph: context tables only reference threads / self (never future milestone tables)
    const fks = db.prepare('PRAGMA foreign_key_list(context_blocks)').all() as Array<{ table: string }>;
    expect(fks.every((f) => f.table === 'threads')).toBe(true);
  });

  it('two concurrent putBlock with same baseVersion: only one succeeds, other VERSION_CONFLICT with latestVersion', () => {
    const db = makeDb();
    const store = new ContextStore(db);

    const first = store.putBlock({
      threadId: 'thr_ctx_1',
      kind: 'goal',
      content: { goal: 'ship feature X' },
      expectedBaseVersion: 0,
      provenance: prov('agent'),
      callerChannel: 'model-tool',
    });
    expect(first.ok).toBe(true);
    if (first.ok) expect(first.block.version).toBe(1);

    // Two competing writes from different ContextStore handles on the same DB file both reading baseVersion=1
    const storeB = new ContextStore(db);
    const rA = store.putBlock({
      threadId: 'thr_ctx_1', kind: 'goal', content: { goal: 'A' }, expectedBaseVersion: 1, provenance: prov('agent'),
    });
    const rB = storeB.putBlock({
      threadId: 'thr_ctx_1', kind: 'goal', content: { goal: 'B' }, expectedBaseVersion: 1, provenance: prov('agent'),
    });
    const results = [rA, rB];
    expect(results.filter((r) => r.ok)).toHaveLength(1);
    const loser = results.find((r) => !r.ok)!;
    if (!loser.ok) {
      expect(loser.code).toBe('VERSION_CONFLICT');
      expect(loser.latestVersion).toBe(2);
    }

    // Race from identical baseVersion=0 at fresh key: run two in same microtask batch
    const batch = [0, 1].map(() =>
      Promise.resolve().then(() =>
        store.putBlock({ threadId: 'thr_ctx_1', kind: 'constraints', content: { c: 1 }, expectedBaseVersion: 0, provenance: prov('system') }),
      ),
    );
    return Promise.all(batch).then((out) => {
      expect(out.filter((r) => r.ok)).toHaveLength(1);
      const fail = out.find((r) => !r.ok)!;
      if (!fail.ok) expect(fail.code).toBe('VERSION_CONFLICT');
    });
  });

  it('version history is immutable; default read returns only latest active version', () => {
    const db = makeDb();
    const store = new ContextStore(db);
    const v1 = store.putBlock({ threadId: 'thr_ctx_1', kind: 'acceptance', content: { tests: ['t1'] }, expectedBaseVersion: 0, provenance: prov() });
    const v2 = store.putBlock({ threadId: 'thr_ctx_1', kind: 'acceptance', content: { tests: ['t1', 't2'] }, expectedBaseVersion: 1, provenance: prov() });
    expect(v1.ok && v2.ok).toBe(true);

    const latest = store.getLatestBlock('thr_ctx_1', 'acceptance')!;
    expect(latest.version).toBe(2);
    expect(latest.content).toEqual({ tests: ['t1', 't2'] });

    const hist = store.listBlockVersions('thr_ctx_1', 'acceptance');
    expect(hist.map((h) => h.version)).toEqual([2, 1]);
    expect(hist.map((h) => h.status)).toEqual(['active', 'superseded']);
    expect(store.getBlockVersion('thr_ctx_1', 'acceptance', 1)!.content).toEqual({ tests: ['t1'] });
    expect(store.getBlockVersion('thr_ctx_1', 'acceptance', 99)).toBeUndefined();
  });

  it('rejects blocks exceeding maxBytes and respects read_only blocks', () => {
    const db = makeDb();
    const store = new ContextStore(db);
    const big = store.putBlock({
      threadId: 'thr_ctx_1', kind: 'constraints', content: { text: 'x'.repeat(2000) }, maxBytes: 1024, provenance: prov(),
    });
    expect(big.ok).toBe(false);
    if (!big.ok) expect(big.code).toBe('FRAME_TOO_LARGE');
    expect(store.getLatestBlock('thr_ctx_1', 'constraints')).toBeUndefined();

    const ro = store.putBlock({
      threadId: 'thr_ctx_1', kind: 'acceptance', content: { locked: true }, readOnly: true, provenance: prov('human_user'), callerChannel: 'local-control',
    });
    expect(ro.ok).toBe(true);
    const overwrite = store.putBlock({
      threadId: 'thr_ctx_1', kind: 'acceptance', content: { locked: false }, expectedBaseVersion: 1, provenance: prov(),
    });
    expect(overwrite.ok).toBe(false);
    if (!overwrite.ok) expect(overwrite.reasonCode).toBe('context_block_read_only');
  });

  it('agent / model-tool provenance cannot forge authorKind human_user; local-control and authenticated-user-ui can', () => {
    const db = makeDb();
    const store = new ContextStore(db);

    const forgedModel = store.putBlock({
      threadId: 'thr_ctx_1', kind: 'goal', content: { a: 1 }, provenance: prov('human_user'), callerChannel: 'model-tool',
    });
    expect(forgedModel.ok).toBe(false);
    if (!forgedModel.ok) expect(forgedModel.code).toBe('POLICY_DENIED');

    // Default callerChannel when omitted is treated as model-tool (fail-safe)
    const forgedDefault = store.putBlock({
      threadId: 'thr_ctx_1', kind: 'goal', content: { a: 2 }, provenance: prov('human_user'),
    });
    expect(forgedDefault.ok).toBe(false);

    const humanOk = store.putBlock({
      threadId: 'thr_ctx_1', kind: 'goal', content: { a: 3 }, provenance: prov('human_user'), callerChannel: 'local-control',
    });
    expect(humanOk.ok).toBe(true);

    const humanUi = store.putBlock({
      threadId: 'thr_ctx_1', kind: 'goal', content: { a: 4 }, expectedBaseVersion: 1, provenance: prov('human_user'), callerChannel: 'authenticated-user-ui',
    });
    expect(humanUi.ok).toBe(true);

    const threadMismatch = store.putBlock({
      threadId: 'thr_other', kind: 'goal', content: {}, provenance: prov('agent'), callerChannel: 'model-tool',
    });
    expect(threadMismatch.ok).toBe(false);
    if (!threadMismatch.ok) expect(threadMismatch.code).toBe('INVALID_INPUT');
  });

  it('redacts secrets before persisting so stored content_json never contains raw secrets', () => {
    const db = makeDb();
    const store = new ContextStore(db);
    const secretToken = 'sk-supersecret123456789';
    const jwt = 'eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJVadQssw5c';
    const pem = '-----BEGIN PRIVATE KEY-----\nMIIBlongprivatekeybytes\n-----END PRIVATE KEY-----';
    const apiKeyValue = 'my-sensitive-password-98765';

    const res = store.putBlock({
      threadId: 'thr_ctx_1',
      kind: 'custom_note',
      content: {
        note: `token is ${secretToken} and bearer Bearer abcdefghijklmnop and ${jwt} and ${pem}`,
        apiKey: apiKeyValue,
        nested: { password: 'pw-123456789', list: [`glpat-1234567890abcd`] },
      },
      provenance: prov('agent'),
    });
    expect(res.ok).toBe(true);
    const raw = (db.prepare('SELECT content_json FROM context_blocks').get() as { content_json: string }).content_json;
    for (const needle of [secretToken, jwt, 'MIIBlongprivatekeybytes', apiKeyValue, 'pw-123456789', 'glpat-1234567890abcd']) {
      expect(raw).not.toContain(needle);
    }
    expect(raw).toContain('<redacted>');

    const r = redactContextSecrets({ api_key: 'k-12345678', text: 'safe text without secrets that should remain verbatim' });
    expect(r).toEqual({ api_key: '<redacted>', text: 'safe text without secrets that should remain verbatim' });
  });
});

describe('ContextRecordsRepo ADR chain, hypotheses and annotations', () => {
  it('manages ADR proposed/accepted/superseded chain queries and keeps links consistent', () => {
    const db = makeDb();
    const repo = new ContextRecordsRepo(db);
    const a1 = repo.createAdr({ threadId: 'thr_adr', title: 'Store choice', decision: 'SQLite WAL', rationale: 'Simple durable local', provenance: prov() });
    expect(a1.status).toBe('proposed');
    repo.acceptAdr(a1.id);
    expect(repo.getAdr(a1.id)?.status).toBe('accepted');

    const s1 = repo.supersedeAdr(a1.id, { rationale: 'Need FTS + concurrent read snapshots', provenance: prov() });
    expect(s1.oldAdr.status).toBe('superseded');
    expect(s1.oldAdr.supersededById).toBe(s1.newAdr.id);
    expect(s1.newAdr.supersedesId).toBe(a1.id);

    const s2 = repo.supersedeAdr(s1.newAdr.id, { decision: 'Postgres remote later', rationale: 'Multi-writer remote future', provenance: prov() });
    const chain = repo.getAdrChain(s2.newAdr.id);
    expect(chain.map((c) => c.id)).toEqual([a1.id, s1.newAdr.id, s2.newAdr.id]);
    expect(chain.map((c) => c.status)).toEqual(['superseded', 'superseded', 'accepted']);

    expect(() => repo.supersedeAdr(a1.id, { provenance: prov() })).toThrowError(/already superseded/);
    expect(repo.listAdrs('thr_adr')).toHaveLength(3);
  });

  it('manages hypotheses open/confirmed/ruled_out with evidence artifactId links and annotations', () => {
    const db = makeDb();
    const repo = new ContextRecordsRepo(db);
    const h = repo.createHypothesis({ threadId: 'thr_h', statement: 'Race in outbox claim', provenance: prov() });
    expect(h.status).toBe('open');
    repo.addHypothesisEvidence(h.id, 'sha256-artifact-1');
    const h2 = repo.addHypothesisEvidence(h.id, 'sha256-artifact-1');
    expect(h2.evidenceArtifactIds).toEqual(['sha256-artifact-1']);

    const confirmed = repo.updateHypothesisStatus(h.id, 'confirmed', 'Reproduced under concurrency');
    expect(confirmed.status).toBe('confirmed');
    expect(confirmed.note).toBe('Reproduced under concurrency');
    expect(repo.listHypotheses('thr_h', 'confirmed')).toHaveLength(1);
    expect(repo.listHypotheses('thr_h', 'ruled_out')).toHaveLength(0);

    const ann = repo.addAnnotation({
      threadId: 'thr_h', artifactId: 'sha256-artifact-1', annotation: 'Root cause line here', lineStart: 12, lineEnd: 14, provenance: prov('human_user'),
    });
    expect(ann.lineStart).toBe(12);
    expect(repo.listAnnotations('thr_h', 'sha256-artifact-1')).toHaveLength(1);
    expect(repo.deleteAnnotation(ann.id)).toBe(true);
    expect(repo.listAnnotations('thr_h')).toHaveLength(0);
  });
});
