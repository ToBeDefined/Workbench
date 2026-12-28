import fs from 'node:fs';
import os from 'node:os';
import type { DatabaseSync } from 'node:sqlite';
import { normalizeLifecyclePolicy, type LifecyclePolicy } from './retention.js';

export type CapacityLevel = 'ok' | 'warn' | 'pressure' | 'critical';

export interface CapacityReport {
  level: CapacityLevel;
  casBytes: number;
  freeDiskBytes: number;
  dbBytes: number;
  walBytes: number;
  casFileCount: number;
  casHighBytes: number;
  casLowBytes: number;
  minFreeDiskBytes: number;
  warnFreeDiskBytes: number;
  recommendedAction: string;
}

const PRESSURE_META_KEY = 'lifecycle.capacity.in_pressure';

function statSizeSafe(p: string): number {
  try { return fs.statSync(p).size; } catch { return 0; }
}

export function readCasBytesFromDb(db: DatabaseSync): { bytes: number; fileCount: number } {
  const r = db.prepare('SELECT COALESCE(SUM(bytes), 0) AS b, COUNT(*) AS c FROM artifacts').get() as { b: number; c: number };
  return { bytes: Number(r.b), fileCount: Number(r.c) };
}

export function readFreeDiskBytes(dir: string): number {
  const st = fs.statfsSync(dir);
  return Number(st.bavail) * Number(st.bsize);
}

export function assessCapacity(input: { db: DatabaseSync; artifactsDir: string; watchDir: string; policy?: Partial<LifecyclePolicy> }): CapacityReport {
  const policy = normalizeLifecyclePolicy(input.policy);
  const { bytes: casBytes, fileCount: casFileCount } = readCasBytesFromDb(input.db);

  let freeDiskBytes: number;
  try {
    freeDiskBytes = readFreeDiskBytes(input.watchDir || input.artifactsDir);
  } catch {
    freeDiskBytes = readFreeDiskBytes(os.tmpdir());
  }

  const mainDbPath = input.db.prepare('PRAGMA database_list').all().find((r) => (r as { name?: string }).name === 'main') as { file?: string } | undefined;
  const dbPath = mainDbPath?.file ? String(mainDbPath.file) : '';
  const dbBytes = dbPath ? statSizeSafe(dbPath) : 0;
  const walBytes = dbPath ? statSizeSafe(`${dbPath}-wal`) : 0;

  // Hysteresis for CAS pressure: enter pressure above casHighBytes, stay in pressure until casBytes < casLowBytes.
  const prevRow = input.db.prepare('SELECT value_json FROM meta WHERE key = ?').get(PRESSURE_META_KEY) as { value_json: string } | undefined;
  const prevPressure = prevRow ? prevRow.value_json === 'true' : false;

  const inPressure = prevPressure ? casBytes >= policy.casLowBytes : casBytes > policy.casHighBytes;
  try {
    input.db.prepare('INSERT INTO meta (key, value_json) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json')
      .run(PRESSURE_META_KEY, inPressure ? 'true' : 'false');
  } catch {}

  let level: CapacityLevel;
  let recommendedAction: string;
  if (freeDiskBytes < policy.minFreeDiskBytes) {
    level = 'critical';
    recommendedAction = 'skip_nonessential_large_artifact_writes_keep_core_metadata_small_writes_allowed';
  } else if (inPressure) {
    level = 'pressure';
    recommendedAction = 'trigger_collectGarbage_and_sweepRetention_down_to_casLowBytes';
  } else if (casBytes >= policy.casHighBytes * 0.85 || freeDiskBytes < policy.warnFreeDiskBytes) {
    level = 'warn';
    recommendedAction = 'monitor_capacity_and_schedule_retention_sweep';
  } else {
    level = 'ok';
    recommendedAction = 'none';
  }

  return {
    level,
    casBytes,
    freeDiskBytes,
    dbBytes,
    walBytes,
    casFileCount,
    casHighBytes: policy.casHighBytes,
    casLowBytes: policy.casLowBytes,
    minFreeDiskBytes: policy.minFreeDiskBytes,
    warnFreeDiskBytes: policy.warnFreeDiskBytes,
    recommendedAction,
  };
}

export function canAcceptArtifactWrite(
  inputOrBytesOrReport: number | CapacityReport | { freeDiskBytes?: number; watchDir?: string; artifactsDir?: string; bytes?: number; kind?: string; level?: string },
  maybeOpts?: number | { bytes?: number; freeDiskBytes?: number; watchDir?: string; artifactsDir?: string; policy?: Partial<LifecyclePolicy>; kind?: string },
): boolean {
  const mOpts: { bytes?: number; freeDiskBytes?: number; watchDir?: string; artifactsDir?: string; policy?: Partial<LifecyclePolicy>; kind?: string } =
    typeof maybeOpts === 'number' ? { bytes: maybeOpts } : (maybeOpts ?? {});
  const policy = normalizeLifecyclePolicy(mOpts.policy);
  const kind = mOpts.kind ?? (typeof inputOrBytesOrReport === 'object' && inputOrBytesOrReport !== null ? (inputOrBytesOrReport as { kind?: string }).kind : undefined);
  // Core state events / metadata small writes are never blocked by artifact pressure guard.
  if (kind === 'metadata' || kind === 'core_event' || kind === 'core_state') return true;
  if (typeof inputOrBytesOrReport === 'object' && inputOrBytesOrReport !== null && (inputOrBytesOrReport as { level?: string }).level === 'critical') return false;

  let freeDiskBytes: number | undefined;
  let writeBytes = mOpts.bytes ?? 0;

  if (typeof inputOrBytesOrReport === 'number') {
    writeBytes = inputOrBytesOrReport;
  }
  if (typeof inputOrBytesOrReport === 'object' && inputOrBytesOrReport !== null) {
    const o = inputOrBytesOrReport as { freeDiskBytes?: number; level?: string; bytes?: number };
    if (typeof o.freeDiskBytes === 'number') freeDiskBytes = o.freeDiskBytes;
    if (o.level === 'critical' && typeof o.freeDiskBytes !== 'number') return kind === 'metadata' || kind === 'core_event';
    if (typeof o.bytes === 'number' && typeof inputOrBytesOrReport !== 'number') writeBytes = o.bytes;
  }
  if (typeof mOpts.freeDiskBytes === 'number') freeDiskBytes = mOpts.freeDiskBytes;
  if (freeDiskBytes === undefined) {
    const dir = mOpts.watchDir ?? mOpts.artifactsDir ?? (typeof inputOrBytesOrReport === 'object' && inputOrBytesOrReport !== null
      ? ((inputOrBytesOrReport as { watchDir?: string; artifactsDir?: string }).watchDir ?? (inputOrBytesOrReport as { artifactsDir?: string }).artifactsDir)
      : undefined) ?? os.tmpdir();
    try { freeDiskBytes = readFreeDiskBytes(dir); } catch { freeDiskBytes = readFreeDiskBytes(os.tmpdir()); }
  }

  return freeDiskBytes - Math.max(0, writeBytes) >= policy.minFreeDiskBytes && freeDiskBytes >= policy.minFreeDiskBytes;
}
