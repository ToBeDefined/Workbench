import type { DatabaseSync } from 'node:sqlite';
import { DeviceTargetSchema, DeviceCapabilitiesSchema, DeviceTargetStateSchema } from '@wb/contracts/devices';
import type { DeviceTarget, DeviceTargetState, DevicePlatform, DeviceKind } from '@wb/contracts/devices';

type DbLike = Pick<DatabaseSync, 'prepare' | 'exec'>;

export interface DeviceRepoFilter {
  platform?: DevicePlatform;
  kind?: DeviceKind;
  state?: DeviceTargetState;
  poolId?: string;
  ownedOnly?: boolean;
}

function safeJsonParse(text: string | null | undefined, fallback: unknown): unknown {
  if (!text) return fallback;
  try { return JSON.parse(text); } catch { return fallback; }
}

export class DeviceRepo {
  readonly db: DbLike;
  readonly now: () => number;

  constructor(db: DbLike, opts: { now?: () => number } = {}) {
    this.db = db;
    this.now = opts.now ?? Date.now;
  }

  private rowToTarget(row: Record<string, unknown>): DeviceTarget {
    return DeviceTargetSchema.parse({
      id: String(row.id),
      platform: row.platform,
      kind: row.kind,
      nativeId: row.native_id,
      name: row.name,
      osVersion: row.os_version ?? '',
      runtimeOrImage: row.runtime_or_image ?? '',
      modelIdentifier: row.model_identifier ?? '',
      ownedByWorkbench: Number(row.owned_by_workbench) === 1,
      poolId: row.pool_id ?? 'default',
      hostRunnerId: row.host_runner_id ?? 'local',
      capabilities: DeviceCapabilitiesSchema.parse(safeJsonParse(row.capabilities_json as string, {})),
      labels: safeJsonParse(row.labels_json as string, {}),
      state: DeviceTargetStateSchema.parse(row.state ?? 'clean'),
    });
  }

  upsertInventory(targets: readonly DeviceTarget[], opts: { now?: number } = {}): number {
    if (targets.length === 0) return 0;
    const now = opts.now ?? this.now();
    this.db.exec('BEGIN IMMEDIATE;');
    try {
      for (const raw of targets) {
        const t = DeviceTargetSchema.parse(raw);
        const existing = this.db
          .prepare('SELECT id FROM devices WHERE platform = ? AND native_id = ?')
          .get(t.platform, t.nativeId) as { id: string } | undefined;
        const effectiveId = existing ? existing.id : t.id;
        const state = t.state ?? 'clean';
        this.db.prepare(
          `INSERT INTO devices (id, platform, kind, native_id, name, os_version, runtime_or_image, model_identifier, owned_by_workbench, pool_id, host_runner_id, capabilities_json, labels_json, state, last_seen_at, created_at, updated_at)
           VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)
           ON CONFLICT(id) DO UPDATE SET
             platform=excluded.platform, kind=excluded.kind, native_id=excluded.native_id, name=excluded.name,
             os_version=excluded.os_version, runtime_or_image=excluded.runtime_or_image, model_identifier=excluded.model_identifier,
             owned_by_workbench=excluded.owned_by_workbench, pool_id=excluded.pool_id, host_runner_id=excluded.host_runner_id,
             capabilities_json=excluded.capabilities_json, labels_json=excluded.labels_json, state=excluded.state,
             last_seen_at=excluded.last_seen_at, updated_at=excluded.updated_at`,
        ).run(
          effectiveId,
          t.platform,
          t.kind,
          t.nativeId,
          t.name,
          t.osVersion,
          t.runtimeOrImage,
          t.modelIdentifier,
          t.ownedByWorkbench ? 1 : 0,
          t.poolId,
          t.hostRunnerId,
          JSON.stringify(t.capabilities),
          JSON.stringify(t.labels),
          state,
          now,
          now,
          now,
        );
      }
      this.db.exec('COMMIT;');
      return targets.length;
    } catch (e) {
      try { this.db.exec('ROLLBACK;'); } catch { /* ignore */ }
      throw e;
    }
  }

  findById(id: string): DeviceTarget | null {
    const row = this.db.prepare('SELECT * FROM devices WHERE id = ?').get(id) as Record<string, unknown> | undefined;
    return row ? this.rowToTarget(row) : null;
  }

  findByNativeId(platform: DevicePlatform, nativeId: string): DeviceTarget | null {
    const row = this.db.prepare('SELECT * FROM devices WHERE platform = ? AND native_id = ?').get(platform, nativeId) as Record<string, unknown> | undefined;
    return row ? this.rowToTarget(row) : null;
  }

  markState(id: string, state: DeviceTargetState, now?: number): DeviceTarget | null {
    const valid = DeviceTargetStateSchema.parse(state);
    const existing = this.findById(id) ?? this.findByNativeId('ios', id) ?? this.findByNativeId('android', id);
    if (!existing) return null;
    this.db.prepare('UPDATE devices SET state = ?, updated_at = ? WHERE id = ?').run(valid, now ?? this.now(), existing.id);
    return this.findById(existing.id);
  }

  list(filter: DeviceRepoFilter = {}): DeviceTarget[] {
    const clauses: string[] = [];
    const args: Array<string | number> = [];
    if (filter.platform !== undefined) { clauses.push('platform = ?'); args.push(filter.platform); }
    if (filter.kind !== undefined) { clauses.push('kind = ?'); args.push(filter.kind); }
    if (filter.state !== undefined) { clauses.push('state = ?'); args.push(filter.state); }
    if (filter.poolId !== undefined) { clauses.push('pool_id = ?'); args.push(filter.poolId); }
    if (filter.ownedOnly !== undefined && filter.ownedOnly) clauses.push('owned_by_workbench = 1');
    const sql = 'SELECT * FROM devices' + (clauses.length > 0 ? ' WHERE ' + clauses.join(' AND ') : '') + ' ORDER BY platform, name, id';
    const rows = this.db.prepare(sql).all(...args) as Array<Record<string, unknown>>;
    return rows.map((r) => this.rowToTarget(r));
  }

  query(filter: DeviceRepoFilter = {}): DeviceTarget[] {
    return this.list(filter);
  }
}
