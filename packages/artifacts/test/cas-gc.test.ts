import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import { Readable } from 'node:stream';
import { afterEach, describe, expect, it } from 'vitest';
import { DatabaseSync } from 'node:sqlite';
import { openArtifactStore } from '../src/cas.js';
import { CANDIDATE_SELECT_SQL } from '../src/gc.js';
import { ARTIFACT_OWNER_KINDS, linkArtifactsInTx, inShortTransaction } from '../src/links.js';
import { createManualClock } from '@wb/contracts/clock';

const dirs: string[] = [];
const dbs: DatabaseSync[] = [];

function setupEnv() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-cas-test-'));
  dirs.push(dir);
  const dbPath = path.join(dir, 'db.sqlite');
  const db = new DatabaseSync(dbPath);
  db.exec('PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 2000;');
  // Load real 001_core.sql (pre-authored)
  db.exec(fs.readFileSync(path.join(process.cwd(), 'packages/storage/migrations/001_core.sql'), 'utf8'));
  dbs.push(db);
  return { dir, dbPath, db, casRoot: path.join(dir, 'cas') };
}

function listAllFiles(dir: string): string[] {
  const out: string[] = [];
  if (!fs.existsSync(dir)) return out;
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, e.name);
    if (e.isDirectory()) out.push(...listAllFiles(p));
    else out.push(p);
  }
  return out;
}

function makeTaskRow(db: DatabaseSync, id: string) {
  db.prepare('INSERT OR IGNORE INTO tasks (id, title, objective, status, autonomy_profile, budget_json, spec_json, created_at, updated_at) VALUES (?,?,?,?,?,?,?,?,?)').run(
    id, 't', 'o', 'running', 'A2', '{}', '{}', 1, 1
  );
}

afterEach(() => {
  while (dbs.length) {
    try {
      dbs.pop()!.close();
    } catch {}
  }
  while (dirs.length) {
    const d = dirs.pop()!;
    if (d.startsWith(os.tmpdir())) fs.rmSync(d, { recursive: true, force: true });
  }
});

describe('CAS putStream & readSlice', () => {
  it('20 concurrent same-content writes leave exactly 1 canonical 0600 file with longest keep_until merged', async () => {
    const { db, casRoot } = setupEnv();
    const clock = createManualClock(1_700_000_000_000);
    const store = await openArtifactStore({ casRoot, db, now: () => clock.now() });
    const content = Buffer.from('hello cas identical content for 20 concurrent writers');
    const expectedSha = crypto.createHash('sha256').update(content).digest('hex');

    const results = await Promise.all(
      Array.from({ length: 20 }, (_, i) =>
        store.putStream(Readable.from([content]), { mimeType: 'text/plain', keepUntilMs: clock.now() + (i + 1) * 10_000 })
      )
    );

    for (const r of results) {
      expect(r.sha256).toBe(expectedSha);
      expect(r.bytes).toBe(content.length);
    }
    const formalFiles = listAllFiles(path.join(casRoot, 'artifacts'));
    expect(formalFiles).toHaveLength(1);
    expect(fs.statSync(formalFiles[0]).mode & 0o777).toBe(0o600);
    expect(fs.readdirSync(path.join(casRoot, 'tmp'))).toHaveLength(0);

    const row = db.prepare('SELECT keep_until, created_at FROM artifacts WHERE sha256 = ?').get(expectedSha) as { keep_until: number };
    expect(row.keep_until).toBe(clock.now() + 200_000);
  });

  it('streams 100MB with peak RSS growth < 32MB and bounded slice reads with binary flag', async () => {
    const { db, casRoot } = setupEnv();
    const store = await openArtifactStore({ casRoot, db });
    const chunk = crypto.randomBytes(65536);

    // 1600 * 64KB = 100 MiB; compute expected hash incrementally in a separate pass without retaining chunks
    const preHash = crypto.createHash('sha256');
    for (let i = 0; i < 1600; i++) preHash.update(chunk);
    const shaExpected = preHash.digest('hex');

    const source = async function* () {
      for (let i = 0; i < 1600; i++) yield chunk;
    };

    if (global.gc) global.gc();
    await new Promise((r) => setTimeout(r, 30));
    const rss0 = process.memoryUsage().rss;
    let peakRss = rss0;
    const sampler = setInterval(() => {
      const r = process.memoryUsage().rss;
      if (r > peakRss) peakRss = r;
    }, 5);

    const res = await store.putStream(source(), { mimeType: 'application/octet-stream' });
    clearInterval(sampler);

    const growthMb = (peakRss - rss0) / (1024 * 1024);
    console.log(`[cas-100MB] peak RSS delta = ${growthMb.toFixed(2)}MB`);
    expect(res.bytes).toBe(100 * 1024 * 1024);
    expect(res.sha256).toBe(shaExpected);
    expect(growthMb).toBeLessThan(32);
    expect(fs.statSync(path.join(casRoot, res.relPath)).mode & 0o777).toBe(0o600);

    const s1 = store.readSlice({ sha256: res.sha256, byteOffset: 100, byteLength: 2000 });
    expect(s1.bytesRead).toBe(2000);
    expect(Buffer.from(s1.base64!, 'base64').equals(chunk.subarray(100, 2100))).toBe(true);
    expect(s1.binary).toBe(true);

    // Byte length cap enforced at 1 MiB
    const sCap = store.readSlice({ sha256: res.sha256, byteOffset: 0, byteLength: 10 * 1024 * 1024 });
    expect(sCap.bytesRead).toBe(1024 * 1024);

    // UTF-8 line slice
    const textLines = Array.from({ length: 20 }, (_, i) => `line-${i + 1}`).join('\n') + '\n';
    const tr = await store.putStream(Buffer.from(textLines), { mimeType: 'text/plain' });
    const ls = store.readSlice({ sha256: tr.sha256, lineStart: 2, lineEnd: 4 });
    expect(ls.binary).toBe(false);
    expect(ls.text).toBe('line-2\nline-3\nline-4');
  }, 30_000);
});

describe('Safe reversible GC, race defense & crash recovery', () => {
  it('protects linked, keep_until and within-grace objects; collects expired orphan leaving trash empty', async () => {
    const { db, casRoot } = setupEnv();
    const clock = createManualClock(1_700_000_000_000);
    const store = await openArtifactStore({ casRoot, db, now: () => clock.now() });
    makeTaskRow(db, 'task_keep_1');

    const baseT = clock.now();
    clock.set(baseT - 10 * 3600_000);
    const A = await store.putStream(Buffer.from('content-A-linked'), { mimeType: 'text/plain' });
    const B = await store.putStream(Buffer.from('content-B-keep'), { mimeType: 'text/plain' });
    const D = await store.putStream(Buffer.from('content-D-orphan'), { mimeType: 'text/plain' });

    // A linked below inside explicit transaction

    clock.set(baseT - 1000);
    const C = await store.putStream(Buffer.from('content-C-young'), { mimeType: 'text/plain' });
    clock.set(baseT);

    // Update keep_until for B and link A properly inside transactions
    db.prepare('UPDATE artifacts SET keep_until = ? WHERE sha256 = ?').run(baseT + 3600_000, B.sha256);
    inShortTransaction(db, (tx) => linkArtifactsInTx(tx, [A.sha256], 'task', 'task_keep_1'));

    const r = await store.collectGarbage({ now: baseT });
    expect(r.deleted).toBe(1);

    expect(db.prepare('SELECT count(*) AS c FROM artifacts WHERE sha256 = ?').get(A.sha256)).toEqual({ c: 1 });
    expect(db.prepare('SELECT count(*) AS c FROM artifacts WHERE sha256 = ?').get(B.sha256)).toEqual({ c: 1 });
    expect(db.prepare('SELECT count(*) AS c FROM artifacts WHERE sha256 = ?').get(C.sha256)).toEqual({ c: 1 });
    expect(db.prepare('SELECT count(*) AS c FROM artifacts WHERE sha256 = ?').get(D.sha256)).toEqual({ c: 0 });
    expect(fs.existsSync(store.getArtifactAbsPath(A.sha256))).toBe(true);
    expect(fs.existsSync(store.getArtifactAbsPath(D.sha256))).toBe(false);
    expect(fs.readdirSync(path.join(casRoot, '.gc-trash'))).toHaveLength(0);
  });

  it('concurrent link inserted after trash rename blocks DELETE via FK NO ACTION and restores file intact', async () => {
    const { db, dbPath, casRoot } = setupEnv();
    const clock = createManualClock(1_700_000_000_000);
    clock.set(clock.now() - 2 * 3600_000);
    const baseNow = clock.now() + 2 * 3600_000;

    let secondConn: DatabaseSync | null = null;
    const store = await openArtifactStore({
      casRoot,
      db,
      now: () => clock.now(),
      hooks: {
        beforeDeleteArtifact: ({ sha256 }) => {
          // Simulate concurrent linker on another connection inserting a reference AFTER rename into trash
          if (!secondConn) {
            secondConn = new DatabaseSync(dbPath);
            secondConn.exec('PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 2000;');
          }
          secondConn.prepare('INSERT INTO artifact_links (sha256, owner_kind, owner_id) VALUES (?, ?, ?)').run(sha256, 'task', 'race-task-id');
        },
      },
    });

    const content = Buffer.from('race-condition-content-payload');
    const expectedSha = crypto.createHash('sha256').update(content).digest('hex');
    const item = await store.putStream(Readable.from([content]), { mimeType: 'text/plain' });
    expect(item.sha256).toBe(expectedSha);

    clock.set(baseNow);
    const r = await store.collectGarbage({ now: clock.now() });
    expect(r.deleted).toBe(0);
    expect(r.restored).toBe(1);
    expect(r.candidates).toBe(1);

    const row = db.prepare('SELECT rel_path FROM artifacts WHERE sha256 = ?').get(item.sha256) as { rel_path: string };
    expect(row.rel_path).toBe(item.relPath);
    expect(db.prepare('SELECT count(*) AS c FROM artifact_links WHERE sha256 = ?').get(item.sha256)).toEqual({ c: 1 });
    const restoredBytes = fs.readFileSync(path.join(casRoot, row.rel_path));
    expect(crypto.createHash('sha256').update(restoredBytes).digest('hex')).toBe(expectedSha);
    expect(fs.readdirSync(path.join(casRoot, '.gc-trash'))).toHaveLength(0);
    secondConn?.close();
  });

  it('recoverGcTrash restores pre-DELETE crash residue and purges post-COMMIT crash residue', async () => {
    const { db, casRoot } = setupEnv();
    const store = await openArtifactStore({ casRoot, db });
    const trashDir = path.join(casRoot, '.gc-trash');

    const e = await store.putStream(Buffer.from('pre-delete-crash-item'), { mimeType: 'text/plain' });
    const eOrig = path.join(casRoot, e.relPath);
    fs.renameSync(eOrig, path.join(trashDir, e.sha256));
    expect(fs.existsSync(eOrig)).toBe(false);

    const f = await store.putStream(Buffer.from('post-commit-crash-item'), { mimeType: 'text/plain' });
    const fOrig = path.join(casRoot, f.relPath);
    fs.renameSync(fOrig, path.join(trashDir, f.sha256));
    db.prepare('DELETE FROM artifacts WHERE sha256 = ?').run(f.sha256);

    // Reopen via openArtifactStore -> startup runs recoverGcTrash automatically
    const reopened = await openArtifactStore({ casRoot, db });
    expect(fs.existsSync(eOrig)).toBe(true);
    expect(fs.readFileSync(eOrig, 'utf8')).toBe('pre-delete-crash-item');
    expect(fs.existsSync(path.join(trashDir, f.sha256))).toBe(false);
    expect(fs.readdirSync(trashDir)).toHaveLength(0);
    expect(db.prepare('SELECT count(*) AS c FROM artifacts WHERE sha256 = ?').get(f.sha256)).toEqual({ c: 0 });
    const slice = reopened.readSlice({ sha256: e.sha256 });
    expect(slice.text).toBe('pre-delete-crash-item');
  });

  it('orphan link reconciliation removes job links without host row, keeps unknown owner_kind links & their object', async () => {
    const { db, casRoot } = setupEnv();
    const clock = createManualClock(1_700_000_000_000);
    clock.set(clock.now() - 5 * 3600_000);
    const tOld = clock.now();
    clock.set(tOld + 5 * 3600_000);
    const store = await openArtifactStore({ casRoot, db, now: () => clock.now() });

    const G = await store.putStream(Buffer.from('G-orphan-job-link'), { mimeType: 'text/plain' });
    const H = await store.putStream(Buffer.from('H-unknown-owner-link'), { mimeType: 'text/plain' });
    // Put both with explicit old created_at to simulate age past grace
    db.prepare('UPDATE artifacts SET created_at = ? WHERE sha256 IN (?, ?)').run(tOld - 3600_000, G.sha256, H.sha256);

    inShortTransaction(db, (tx) => linkArtifactsInTx(tx, [G.sha256], 'job', 'job-does-not-exist-999'));
    // Unknown owner_kind rejected by linkArtifactsInTx, inserted directly via SQL to simulate legacy/future row
    expect(() => inShortTransaction(db, (tx) => linkArtifactsInTx(tx, [H.sha256], 'context_block_future', 'cb-1'))).toThrow();
    db.prepare('INSERT INTO artifact_links (sha256, owner_kind, owner_id) VALUES (?, ?, ?)').run(H.sha256, 'context_block_future', 'cb-1');

    const r = await store.collectGarbage({ now: clock.now() });
    expect(r.orphanLinksRemoved).toBeGreaterThanOrEqual(1);
    expect(db.prepare('SELECT count(*) AS c FROM artifact_links WHERE owner_kind = ?').get('job')).toEqual({ c: 0 });
    expect(db.prepare('SELECT count(*) AS c FROM artifacts WHERE sha256 = ?').get(G.sha256)).toEqual({ c: 0 });

    expect(db.prepare('SELECT count(*) AS c FROM artifact_links WHERE owner_kind = ?').get('context_block_future')).toEqual({ c: 1 });
    expect(db.prepare('SELECT count(*) AS c FROM artifacts WHERE sha256 = ?').get(H.sha256)).toEqual({ c: 1 });
    expect(fs.existsSync(store.getArtifactAbsPath(H.sha256))).toBe(true);
  });

  it('defers GC when cas-backup-gc lease held, protects active .tmp files, and EXPLAIN uses indexed SEARCH', async () => {
    const { db, casRoot } = setupEnv();
    const clock = createManualClock(1_700_000_000_000);
    const store = await openArtifactStore({ casRoot, db, now: () => clock.now() });
    const now = clock.now();

    const oldOrphan = await store.putStream(Buffer.from('old-orphan-for-defer-test'), { mimeType: 'text/plain' });
    db.prepare('UPDATE artifacts SET created_at = ? WHERE sha256 = ?').run(now - 7200_000, oldOrphan.sha256);

    // Simulate backup holding cas-backup-gc lease
    db.prepare(
      "INSERT INTO resource_leases (id, resource_key, kind, runner_id, fencing_token, state, meta_json, acquired_at, heartbeat_at) VALUES ('lease-backup-sim', 'cas-backup-gc', 'custom', 'backup-runner', 1, 'held', '{}', ?, ?)"
    ).run(now, now);

    const deferred = await store.collectGarbage({ now });
    expect(deferred.deferred).toBe('backup_in_progress');
    expect(deferred.deleted).toBe(0);
    expect(db.prepare('SELECT count(*) AS c FROM artifacts WHERE sha256 = ?').get(oldOrphan.sha256)).toEqual({ c: 1 });

    // Release backup lease
    db.prepare("UPDATE resource_leases SET state = 'released', released_at = ? WHERE id = 'lease-backup-sim'").run(now);

    // Active .tmp protection with real in-flight slow stream
    const tmpDir = path.join(casRoot, 'tmp');
    const staleFile = path.join(tmpDir, 'stale-orphan.tmp');
    fs.writeFileSync(staleFile, 'stale bytes');
    const oldTimeSec = (now - 3 * 86_400_000) / 1000;
    fs.utimesSync(staleFile, oldTimeSec, oldTimeSec);

    let inFlightTmpName = '';
    let releaseSecond!: () => void;
    const gate2 = new Promise<void>((resolve) => { releaseSecond = resolve; });

    const slowSource = async function* () {
      yield Buffer.from('part-one-');
      await gate2;
      yield Buffer.from('part-two');
    };

    const putPromise = store.putStream(slowSource(), { mimeType: 'text/plain' });
    // Poll tmp dir until our in-flight .tmp file appears (bounded)
    const deadline = Date.now() + 2000;
    while (Date.now() < deadline) {
      const tmps = fs.readdirSync(tmpDir).filter((f) => f.endsWith('.tmp'));
      if (tmps.length > 0) {
        inFlightTmpName = tmps[0];
        break;
      }
      await new Promise((r) => setTimeout(r, 5));
    }
    expect(inFlightTmpName).toBeTruthy();
    const activeTmpAbs = path.join(tmpDir, inFlightTmpName);
    // Make active file also look old by mtime
    fs.utimesSync(activeTmpAbs, oldTimeSec, oldTimeSec);
    expect(store.activeTmpCount).toBe(1);

    // Run sweep while stream blocked mid-write
    const sw = store.sweepTempFiles({ now });
    expect(fs.existsSync(activeTmpAbs)).toBe(true);
    expect(fs.existsSync(staleFile)).toBe(false);
    expect(sw.removedFiles).toBe(1);

    releaseSecond();
    const donePut = await putPromise;
    expect(donePut.bytes).toBe('part-one-part-two'.length);
    expect(store.activeTmpCount).toBe(0);

    // EXPLAIN QUERY PLAN on candidate SQL: artifacts_created + artifact_links covering index, no SCAN
    const plan = db.prepare('EXPLAIN QUERY PLAN ' + CANDIDATE_SELECT_SQL).all(now - 900_000, now, 500) as Array<{ detail: string }>;
    const details = plan.map((p) => p.detail).join(' | ');
    expect(details).toContain('SEARCH a USING INDEX artifacts_created');
    expect(details).toContain('COVERING INDEX');
    expect(details).not.toContain('SCAN ');

    // Static source checks: no payload_json scans, no LIKE '%sha%', unlink only after committed flag
    const gcSrc = fs.readFileSync(path.join(process.cwd(), 'packages/artifacts/src/gc.ts'), 'utf8');
    expect(gcSrc).not.toContain('payload_json');
    expect(gcSrc).not.toMatch(/LIKE\s+'%sha/i);
    const commitIdx = gcSrc.indexOf('committed = true;');
    const unlinkIdx = gcSrc.lastIndexOf('fs.unlinkSync(trashAbs)');
    const deleteTxIdx = gcSrc.lastIndexOf("tx.prepare('DELETE FROM artifacts WHERE sha256 = ?')");
    expect(commitIdx).toBeGreaterThan(deleteTxIdx);
    expect(unlinkIdx).toBeGreaterThan(commitIdx);
    expect(ARTIFACT_OWNER_KINDS).toHaveProperty('task');
  });
});
