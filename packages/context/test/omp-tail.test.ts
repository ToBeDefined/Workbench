import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import type { DatabaseSync } from 'node:sqlite';
import { afterEach, describe, expect, it } from 'vitest';
import { openDatabase, closeDatabase } from '@wb/storage/db';
import { runMigrations } from '@wb/storage/migrate';
import { tailJsonlFile } from '../src/omp-jsonl-tail.js';
import { discoverOmpSessions, clearOmpDiscoveryCache } from '../src/omp-discovery.js';
import { ObservedSessionObserver, observeOmpSessionFile } from '../src/observed-sessions.js';

const dirs: string[] = [];
const dbs: DatabaseSync[] = [];

afterEach(() => {
  while (dbs.length) {
    try { closeDatabase(dbs.pop()!); } catch {}
  }
  while (dirs.length) {
    try { fs.rmSync(dirs.pop()!, { recursive: true, force: true }); } catch {}
  }
  clearOmpDiscoveryCache();
});

function makeDir(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-omp-tail-'));
  dirs.push(d);
  return d;
}

function setupDb(): DatabaseSync {
  const dir = makeDir();
  const db = openDatabase(path.join(dir, 'wb.db'));
  runMigrations(db);
  dbs.push(db);
  return db;
}

function ompLine(obj: Record<string, unknown>): string {
  return JSON.stringify(obj) + '\n';
}

function sha256File(p: string): string {
  return crypto.createHash('sha256').update(fs.readFileSync(p)).digest('hex');
}

describe('tailJsonlFile', () => {
  it('retains offset at last newline for trailing half-line and reads it once after completion', () => {
    const dir = makeDir();
    const file = path.join(dir, 's.jsonl');
    const l1 = ompLine({ type: 'session', version: 3, id: 'sess_1', cwd: '/tmp/p' });
    const l2Full = JSON.stringify({ type: 'message', id: 'e1', message: { role: 'user', content: '你好，世界 🌍' } });
    const half = l2Full.slice(0, 18);
    fs.writeFileSync(file, l1 + half, 'utf8');

    const r1 = tailJsonlFile(file, 0);
    expect(r1.lines).toHaveLength(1);
    expect(r1.entries[0]!.value).toMatchObject({ id: 'sess_1' });
    expect(r1.nextOffset).toBe(Buffer.byteLength(l1, 'utf8'));
    expect(r1.hasMore).toBe(false);

    // Complete the line
    fs.appendFileSync(file, l2Full.slice(18) + '\n', 'utf8');
    const r2 = tailJsonlFile(file, r1.nextOffset);
    expect(r2.lines).toHaveLength(1);
    expect(r2.entries[0]!.value).toMatchObject({ id: 'e1' });
    expect(r2.nextOffset).toBe(Buffer.byteLength(l1 + l2Full + '\n', 'utf8'));

    const r3 = tailJsonlFile(file, r2.nextOffset);
    expect(r3.lines).toHaveLength(0);
    expect(r3.nextOffset).toBe(r2.nextOffset);
  });

  it('resets to offset 0 when file shrinks or inode changes', () => {
    const dir = makeDir();
    const file = path.join(dir, 's.jsonl');
    fs.writeFileSync(file, ompLine({ id: 'a' }) + ompLine({ id: 'b' }));
    const r1 = tailJsonlFile(file, 0);
    expect(r1.lines).toHaveLength(2);

    fs.writeFileSync(file, ompLine({ id: 'c' }));
    const r2 = tailJsonlFile(file, r1.nextOffset);
    expect(r2.resetOccurred).toBe(true);
    expect(r2.startOffset).toBe(0);
    expect(r2.lines).toHaveLength(1);
    expect(JSON.parse(r2.lines[0]!).id).toBe('c');
  });

  it('skips oversized lines and caps runaway unterminated tails', () => {
    const dir = makeDir();
    const file = path.join(dir, 'big.jsonl');
    const big = 'x'.repeat(5_000);
    fs.writeFileSync(file, big + '\n' + ompLine({ id: 'ok' }));
    const r = tailJsonlFile(file, 0, { maxLineBytes: 2_048 });
    expect(r.skippedOversizedLines).toBe(1);
    expect(r.lines).toHaveLength(1);
    expect(JSON.parse(r.lines[0]!).id).toBe('ok');

    fs.writeFileSync(file, 'y'.repeat(6_000));
    const r2 = tailJsonlFile(file, 0, { maxLineBytes: 2_048 });
    expect(r2.skippedOversizedLines).toBe(1);
    expect(r2.lines).toHaveLength(0);
    expect(r2.nextOffset).toBe(6_000);
  });
});

describe('discoverOmpSessions', () => {
  it('scans nested roots, parses title slot and header without synthesizing project dirs, and hits mtime/size cache', () => {
    const dir = makeDir();
    const nested = path.join(dir, 'nested-dir', 'sub');
    fs.mkdirSync(nested, { recursive: true });
    const f1 = path.join(nested, '2026-12-28_sess-abc.jsonl');
    fs.writeFileSync(
      f1,
      JSON.stringify({ type: 'title', v: 1, title: 'Fix login bug' }) + '\n' +
        JSON.stringify({ type: 'session', version: 3, id: 'sess-abc', cwd: '/Users/dev/projX' }) + '\n',
    );
    fs.writeFileSync(path.join(dir, 'ignore.txt'), 'not jsonl');

    const cache = new Map<string, { size: number; mtimeMs: number; result: never }>() as never;
    const r1 = discoverOmpSessions({ roots: dir, cache });
    expect(r1.sessions).toHaveLength(1);
    expect(r1.sessions[0]).toMatchObject({ sessionId: 'sess-abc', title: 'Fix login bug', cwd: '/Users/dev/projX', version: 3 });
    expect(r1.cacheHits).toBe(0);

    const r2 = discoverOmpSessions({ roots: dir, cache });
    expect(r2.cacheHits).toBe(1);
    expect(r2.sessions[0]!.cacheHit).toBe(true);
    expect(r2.sessions[0]!.title).toBe('Fix login bug');

    // Profile dir option resolves sessions/ subdirectory without inventing project folder names
    const prof = path.join(dir, 'profile-a');
    fs.mkdirSync(path.join(prof, 'sessions'), { recursive: true });
    fs.copyFileSync(f1, path.join(prof, 'sessions', 'other.jsonl'));
    const r3 = discoverOmpSessions({ profileDir: prof });
    expect(r3.sessions.map((s) => s.sessionId)).toContain('sess-abc');
  });
});

describe('ObservedSessionObserver', () => {
  it('handles trailing half-line once, resets on truncation with dedupe, never mutates source file, and marks external leaseOwner', async () => {
    const db = setupDb();
    const dir = makeDir();
    const file = path.join(dir, 'active.jsonl');
    const sessionId = 'sess-live-1';

    const header = { type: 'session', version: 3, id: sessionId, timestamp: '2026-12-28T01:00:00.000Z', cwd: '/tmp/work' };
    const m1 = { type: 'message', id: 'entry-1', timestamp: '2026-12-28T01:00:05.000Z', message: { role: 'user', content: 'hello api key sk-ant-api03-ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789' } };
    const m2 = { type: 'message', id: 'entry-2', timestamp: '2026-12-28T01:00:10.000Z', message: { role: 'assistant', content: [{ type: 'text', text: 'reply' }] } };

    const m2Json = JSON.stringify(m2);
    fs.writeFileSync(file, ompLine(header) + ompLine(m1) + m2Json.slice(0, 25), 'utf8');

    const probeCalls: string[][] = [];
    const observer = new ObservedSessionObserver({
      db,
      leaseProbe: async (ids) => {
        probeCalls.push(ids);
        return { held: [sessionId] };
      },
    });

    const r1 = await observer.observeFile(file);
    expect(r1.sessionId).toBe(sessionId);
    expect(r1.insertedCount).toBe(1);
    expect(r1.leaseOwner).toBe('external_interactive');
    expect(r1.binding.leaseOwner).toBe('external_interactive');
    expect(probeCalls.length).toBeGreaterThanOrEqual(1);

    const rowHashBefore = db.prepare('SELECT COUNT(*) as c FROM session_bindings WHERE active_writer_key IS NOT NULL').get() as { c: number };
    expect(rowHashBefore.c).toBe(0);

    const hashBefore = sha256File(file);
    const mtimeBefore = fs.statSync(file).mtimeMs;
    const sizeBefore = fs.statSync(file).size;
    await observer.observeFile(file);
    expect(sha256File(file)).toBe(hashBefore);
    expect(fs.statSync(file).mtimeMs).toBe(mtimeBefore);
    expect(fs.statSync(file).size).toBe(sizeBefore);

    // Complete m2 -> read exactly once
    fs.appendFileSync(file, m2Json.slice(25) + '\n');
    const r2 = await observer.observeFile(file);
    expect(r2.insertedCount).toBe(1);
    expect(r2.duplicateCount).toBe(0);
    const r3 = await observer.observeFile(file);
    expect(r3.insertedCount).toBe(0);
    expect(r3.duplicateCount).toBe(0);

    // Truncate and rewrite with m1 repeated + compaction + reset_boundary + new m3
    const m3 = { type: 'message', id: 'entry-3', timestamp: '2026-12-28T01:01:00.000Z', message: { role: 'user', content: 'after compact' } };
    const comp = { type: 'compaction', id: 'comp-1', timestamp: '2026-12-28T01:00:50.000Z', summary: 'summary of prior' };
    const reset = { type: 'custom', customType: 'reset_boundary', id: 'rst-1', timestamp: '2026-12-28T01:00:55.000Z' };
    fs.writeFileSync(file, ompLine(header) + ompLine(m1) + ompLine(m2) + ompLine(comp) + ompLine(reset) + ompLine(m3), 'utf8');

    // Recreate file (inode change) with previously seen m1/m2 plus new comp/reset/m3
    fs.rmSync(file);
    fs.writeFileSync(file, ompLine(header) + ompLine(m1) + ompLine(m2) + ompLine(comp) + ompLine(reset) + ompLine(m3), 'utf8');
    const r4 = await observer.observeFile(file);
    expect(r4.resetOccurred).toBe(true);
    expect(r4.insertedCount).toBe(3); // comp, reset, m3
    expect(r4.duplicateCount).toBe(2); // m1, m2 deduped

    // Now shrink file drastically and verify size-based reset
    fs.writeFileSync(file, ompLine(header) + ompLine(m1));
    const r5 = await observer.observeFile(file);
    expect(r5.resetOccurred).toBe(true);
    expect(r5.insertedCount).toBe(0);
    expect(r5.duplicateCount).toBe(1);

    const evRows = db.prepare("SELECT type, dedupe_key, payload_json FROM events WHERE thread_id = ? ORDER BY seq").all(r1.threadId) as Array<{ type: string; dedupe_key: string; payload_json: string }>;
    const types = evRows.map((e) => e.type);
    expect(types).toContain('observed_message');
    expect(types).toContain('observed_compaction');
    expect(types).toContain('observed_reset_boundary');
    expect(new Set(evRows.map((e) => e.dedupe_key)).size).toBe(evRows.length);
    const m1Row = evRows.find((e) => e.dedupe_key === `omp:${sessionId}:entry-1`)!;
    expect(m1Row.payload_json).not.toContain('sk-ant-api03-');
    expect(m1Row.payload_json).toContain('originKind');

    const block = db.prepare("SELECT content_json FROM context_blocks WHERE thread_id = ? AND kind = 'thread_origin_meta'").get(r1.threadId) as { content_json: string } | undefined;
    expect(block).toBeDefined();
    expect(JSON.parse(block!.content_json)).toMatchObject({ originKind: 'observed' });

    const bindingRow = db.prepare('SELECT status, config_json, active_writer_key FROM session_bindings WHERE id = ?').get(r1.bindingId) as { status: string; config_json: string; active_writer_key: string | null };
    expect(bindingRow.status).toBe('observed');
    expect(bindingRow.active_writer_key).toBeNull();
    expect(JSON.parse(bindingRow.config_json).leaseOwner).toBe('external_interactive');
    expect(JSON.parse(bindingRow.config_json).originKind).toBe('observed');

    // Standalone helper works too
    const standalone = await observeOmpSessionFile(db, file);
    expect(standalone.ok).toBe(true);
    expect(standalone.insertedCount).toBe(0);
  });

  it('writes observed events into a specified target thread without taking writer lease', async () => {
    const db = setupDb();
    const dir = makeDir();
    const file = path.join(dir, 'foreign.jsonl');
    fs.writeFileSync(
      file,
      ompLine({ type: 'session', version: 3, id: 's-ext', cwd: '/x' }) +
        ompLine({ type: 'message', id: 'm-1', message: { role: 'user', content: 'hi' } }),
    );
    const res = await observeOmpSessionFile(db, file, { threadId: 'thread_target_manual', leaseProbe: () => [] });
    expect(res.threadId).toBe('thread_target_manual');
    expect(res.leaseOwner).toBe('none_observed');
    const ev = db.prepare('SELECT thread_id FROM events WHERE dedupe_key = ?').get('omp:s-ext:m-1') as { thread_id: string };
    expect(ev.thread_id).toBe('thread_target_manual');
  });
});
