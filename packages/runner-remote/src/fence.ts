import { DatabaseSync } from 'node:sqlite';
import fs from 'node:fs';
import path from 'node:path';

export function openRunnerLocalDatabase(dbPath: string): DatabaseSync {
  if (dbPath !== ':memory:') {
    fs.mkdirSync(path.dirname(dbPath), { recursive: true, mode: 0o700 });
  }
  const db = new DatabaseSync(dbPath);
  db.exec('PRAGMA busy_timeout = 100;');
  db.exec('PRAGMA journal_mode = WAL;');
  db.exec('PRAGMA synchronous = NORMAL;');
  if (dbPath !== ':memory:') {
    try { fs.chmodSync(dbPath, 0o600); } catch { /* ignore chmod on unsupported fs */ }
  }
  return db;
}

export function ensureRunnerMetaTable(db: DatabaseSync): void {
  db.exec(`
    CREATE TABLE IF NOT EXISTS runner_local_meta (
      key TEXT PRIMARY KEY,
      value TEXT NOT NULL
    );
  `);
}

export class FenceRejectionError extends Error {
  readonly code = 'STALE_GENERATION';

  constructor(incoming: number, maxSeen: number) {
    super(`STALE_GENERATION: fencingToken ${incoming} is older than max seen ${maxSeen}`);
    this.name = 'FenceRejectionError';
  }
}

export class GenerationFence {
  readonly db: DatabaseSync;
  private readonly ownsDb: boolean;
  private readonly keyToken = 'max_fencing_token';
  private readonly keyGeneration = 'runner_generation';

  constructor(dbOrPath: DatabaseSync | string) {
    if (typeof dbOrPath === 'string') {
      this.db = openRunnerLocalDatabase(dbOrPath);
      this.ownsDb = true;
    } else {
      this.db = dbOrPath;
      this.ownsDb = false;
    }
    ensureRunnerMetaTable(this.db);
  }

  private readNumber(key: string): number {
    const row = this.db.prepare('SELECT value FROM runner_local_meta WHERE key = ?').get(key) as { value?: string } | undefined;
    const n = row && row.value !== undefined ? Number(row.value) : 0;
    return Number.isFinite(n) ? n : 0;
  }

  private writeNumber(key: string, value: number): void {
    this.db.prepare(`
      INSERT INTO runner_local_meta (key, value) VALUES (?, ?)
      ON CONFLICT(key) DO UPDATE SET value = excluded.value
    `).run(key, String(value));
  }

  getMaxFencingToken(): number {
    return this.readNumber(this.keyToken);
  }

  getRunnerGeneration(): number {
    return this.readNumber(this.keyGeneration);
  }

  observeFencingToken(fencingToken: number): { accepted: boolean; maxFencingToken: number; code?: string } {
    const token = Number(fencingToken);
    if (!Number.isFinite(token) || token < 0) {
      return { accepted: false, maxFencingToken: this.getMaxFencingToken(), code: 'INVALID_FENCING_TOKEN' };
    }
    const maxSeen = this.getMaxFencingToken();
    if (token < maxSeen) {
      return { accepted: false, maxFencingToken: maxSeen, code: 'STALE_GENERATION' };
    }
    if (token > maxSeen) {
      this.writeNumber(this.keyToken, Math.floor(token));
    }
    return { accepted: true, maxFencingToken: Math.max(maxSeen, Math.floor(token)) };
  }

  assertFencingToken(fencingToken: number): void {
    const r = this.observeFencingToken(fencingToken);
    if (!r.accepted) throw new FenceRejectionError(fencingToken, r.maxFencingToken);
  }

  bumpRunnerGeneration(minGeneration?: number): number {
    const next = Math.max(this.getRunnerGeneration() + 1, minGeneration ?? 0);
    this.writeNumber(this.keyGeneration, next);
    return next;
  }

  close(): void {
    if (this.ownsDb) this.db.close();
  }
}

export function assertFencingTokenPure(currentMax: number, incoming: number): { ok: boolean; code?: string } {
  if (!Number.isFinite(incoming) || incoming < currentMax) return { ok: false, code: 'STALE_GENERATION' };
  return { ok: true };
}
