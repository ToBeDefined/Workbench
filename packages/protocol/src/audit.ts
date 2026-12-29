import { createHash } from 'node:crypto';

export const REDACTED_AUDIT_VALUE = '[REDACTED]';
export const AUDIT_DETAIL_MAX_STRING = 512;
export const AUDIT_DETAIL_MAX_ARRAY = 50;
export const AUDIT_DETAIL_MAX_DEPTH = 6;

const SENSITIVE_KEY_RE = /token|secret|password|passwd|authorization|cookie|setcookie|dpop|proof|privatekey|spki|credential|csrftoken|apikey/i;

export interface AuditStatementLike {
  get(...args: unknown[]): unknown;
  all(...args: unknown[]): unknown[];
  run(...args: unknown[]): { changes?: number | bigint; lastInsertRowid?: number | bigint };
}

export interface AuditDbLike {
  prepare(sql: string): AuditStatementLike;
  exec?(sql: string): void;
}

export interface AuditEntryInput {
  ts?: number | undefined;
  actorPrincipalId?: string | undefined;
  actorAccountId?: string | undefined;
  authMethod?: string | undefined;
  remoteIp?: string | undefined;
  riskClass?: 'low' | 'medium' | 'high' | undefined;
  action: string;
  targetKind?: string | undefined;
  targetId?: string | undefined;
  outcome: 'allow' | 'deny' | 'error';
  detail?: unknown;
}

export interface AuditRecordResult {
  id: number;
  prevHash: string;
  entryHash: string;
  prev_hash: string;
  entry_hash: string;
  detailJson: string;
  detail_json: string;
  ts: number;
}

export function canonicalJson(value: unknown): string {
  return serializeCanonical(value, new WeakSet<object>());
}

function serializeCanonical(value: unknown, stack: WeakSet<object>): string {
  if (value === null || value === undefined) return 'null';
  const t = typeof value;
  if (t === 'number') {
    return Number.isFinite(value as number) ? JSON.stringify(value) : 'null';
  }
  if (t === 'boolean') return value === true ? 'true' : 'false';
  if (t === 'string') return JSON.stringify(value);
  if (t === 'bigint') return JSON.stringify(Number(value));
  if (t !== 'object') return 'null';

  const obj = value as object;
  if (stack.has(obj)) throw new Error('canonicalJson cannot serialize circular structures');
  stack.add(obj);
  try {
    if (Array.isArray(value)) {
      return `[${value.map((v) => serializeCanonical(v, stack)).join(',')}]`;
    }
    const rec = value as Record<string, unknown>;
    const keys = Object.keys(rec).filter((k) => rec[k] !== undefined && typeof rec[k] !== 'function').sort();
    const pairs = keys.map((k) => `${JSON.stringify(k)}:${serializeCanonical(rec[k], stack)}`);
    return `{${pairs.join(',')}}`;
  } finally {
    stack.delete(obj);
  }
}

export function redactAuditDetail(detail: unknown): unknown {
  return walkRedact(detail, 0, new WeakSet<object>());
}

function isUrlLike(s: string): boolean {
  return /^https?:\/\//i.test(s) || /^wss?:\/\//i.test(s);
}

function stripUrlQuery(s: string): string {
  if (!isUrlLike(s) || !s.includes('?')) return s;
  try {
    const u = new URL(s);
    return `${u.origin}${u.pathname}`;
  } catch {
    const idx = s.indexOf('?');
    return idx >= 0 ? s.slice(0, idx) : s;
  }
}

function isPlainObj(v: object): boolean {
  const p = Object.getPrototypeOf(v);
  return p === Object.prototype || p === null;
}

function walkRedact(value: unknown, depth: number, ancestors: WeakSet<object>): unknown {
  if (value === null || value === undefined) return value ?? null;
  const t = typeof value;
  if (typeof value === 'string') {
    const stripped = stripUrlQuery(value);
    return stripped.length > AUDIT_DETAIL_MAX_STRING ? stripped.slice(0, AUDIT_DETAIL_MAX_STRING) : stripped;
  }
  if (t === 'number') return Number.isFinite(value as number) ? value : null;
  if (t === 'boolean') return value;
  if (t === 'bigint') return Number(value);
  if (t !== 'object') return String(value);

  const obj = value as object;
  if (ancestors.has(obj)) return '[CIRCULAR]';
  if (depth >= AUDIT_DETAIL_MAX_DEPTH) return '[MAX_DEPTH]';
  ancestors.add(obj);
  try {
    if (Array.isArray(value)) {
      return value.slice(0, AUDIT_DETAIL_MAX_ARRAY).map((item) => walkRedact(item, depth + 1, ancestors));
    }
    if (!isPlainObj(obj)) {
      if (obj instanceof Date) return obj.toISOString();
      return {};
    }
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(obj as Record<string, unknown>)) {
      const lowerKey = k.toLowerCase();
      const compactKey = lowerKey.replace(/[_-]/g, '');
      if (SENSITIVE_KEY_RE.test(compactKey) || lowerKey.includes('set-cookie')) {
        out[k] = REDACTED_AUDIT_VALUE;
      } else {
        out[k] = walkRedact(v, depth + 1, ancestors);
      }
    }
    return out;
  } finally {
    ancestors.delete(obj);
  }
}

function sha256Hex(s: string): string {
  return createHash('sha256').update(s, 'utf8').digest('hex');
}

function execSafe(db: AuditDbLike, sql: string): void {
  if (typeof db.exec === 'function') db.exec(sql);
}

function insertAuditRowInTransaction(entry: AuditEntryInput, db: AuditDbLike, nowFallback: number): AuditRecordResult {
  const tail = db.prepare('SELECT id, entry_hash FROM remote_audit_log ORDER BY id DESC LIMIT 1').get() as { id?: number | bigint; entry_hash?: string } | undefined;
  let nextId = 1;
  let prevHash = '0'.repeat(64);
  if (tail && tail.id !== undefined && tail.id !== null) {
    nextId = Number(tail.id) + 1;
    prevHash = String(tail.entry_hash ?? prevHash);
  }

  const ts = typeof entry.ts === 'number' ? entry.ts : nowFallback;
  const detailJson = canonicalJson(redactAuditDetail(entry.detail ?? {}));
  const payload = {
    id: nextId,
    ts,
    actor_principal_id: entry.actorPrincipalId ?? null,
    actor_account_id: entry.actorAccountId ?? null,
    auth_method: entry.authMethod ?? null,
    remote_ip: entry.remoteIp ?? null,
    risk_class: entry.riskClass ?? 'low',
    action: entry.action,
    target_kind: entry.targetKind ?? null,
    target_id: entry.targetId ?? null,
    outcome: entry.outcome,
    detail_json: detailJson,
  };
  const entryHash = sha256Hex(`${prevHash}\n${canonicalJson(payload)}`);

  db.prepare(
    'INSERT INTO remote_audit_log (id, ts, actor_principal_id, actor_account_id, auth_method, remote_ip, risk_class, action, target_kind, target_id, outcome, detail_json, prev_hash, entry_hash) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?)',
  ).run(
    payload.id,
    payload.ts,
    payload.actor_principal_id,
    payload.actor_account_id,
    payload.auth_method,
    payload.remote_ip,
    payload.risk_class,
    payload.action,
    payload.target_kind,
    payload.target_id,
    payload.outcome,
    payload.detail_json,
    prevHash,
    entryHash,
  );

  return {
    id: payload.id,
    prevHash,
    entryHash,
    prev_hash: prevHash,
    entry_hash: entryHash,
    detailJson,
    detail_json: detailJson,
    ts,
  };
}

export interface VerifyAuditChainOptions {
  fromId?: number | undefined;
  toId?: number | undefined;
  expectedPrevHash?: string | undefined;
}

export interface VerifyAuditChainResult {
  ok: boolean;
  checked: number;
  brokenAtId?: number | undefined;
  reason?: string | undefined;
}

export function verifyAuditChain(db: AuditDbLike, options: VerifyAuditChainOptions = {}): VerifyAuditChainResult {
  const where: string[] = [];
  const args: unknown[] = [];
  if (options.fromId !== undefined) {
    where.push('id >= ?');
    args.push(options.fromId);
  }
  if (options.toId !== undefined) {
    where.push('id <= ?');
    args.push(options.toId);
  }
  const sql = `SELECT id, ts, actor_principal_id, actor_account_id, auth_method, remote_ip, risk_class, action, target_kind, target_id, outcome, detail_json, prev_hash, entry_hash FROM remote_audit_log ${where.length > 0 ? `WHERE ${where.join(' AND ')}` : ''} ORDER BY id ASC`;
  const rows = db.prepare(sql).all(...args) as Array<Record<string, unknown>>;

  if (rows.length === 0) return { ok: true, checked: 0 };

  let expectedPrevHash: string;
  let checked = 0;
  const explicitAnchor = options.fromId !== undefined || options.expectedPrevHash !== undefined;

  if (options.expectedPrevHash !== undefined) {
    expectedPrevHash = options.expectedPrevHash;
  } else if (!explicitAnchor) {
    expectedPrevHash = '0'.repeat(64);
  } else {
    expectedPrevHash = String(rows[0].prev_hash ?? '');
  }

  for (let i = 0; i < rows.length; i += 1) {
    const r = rows[i];
    const id = Number(r.id);
    const detailJson = String(r.detail_json ?? '');

    if (!explicitAnchor && i === 0 && (id !== 1 || String(r.prev_hash) !== '0'.repeat(64))) {
      return { ok: false, checked: 0, brokenAtId: id, reason: 'chain_head_invalid' };
    }
    if (String(r.prev_hash) !== expectedPrevHash) {
      return { ok: false, checked, brokenAtId: id, reason: 'prev_hash_link_mismatch' };
    }

    // detail_json canonical string check (prevents reordering/pretty-printing strings without changing semantics).
    let detailParsed: unknown;
    try {
      detailParsed = JSON.parse(detailJson);
    } catch {
      return { ok: false, checked, brokenAtId: id, reason: 'detail_json_invalid_json' };
    }
    if (canonicalJson(detailParsed) !== detailJson) {
      return { ok: false, checked, brokenAtId: id, reason: 'detail_json_not_canonical' };
    }

    const payload = {
      id: Number(r.id),
      ts: Number(r.ts),
      actor_principal_id: r.actor_principal_id ?? null,
      actor_account_id: r.actor_account_id ?? null,
      auth_method: r.auth_method ?? null,
      remote_ip: r.remote_ip ?? null,
      risk_class: r.risk_class,
      action: r.action,
      target_kind: r.target_kind ?? null,
      target_id: r.target_id ?? null,
      outcome: r.outcome,
      detail_json: detailJson,
    };
    const recomputed = sha256Hex(`${expectedPrevHash}\n${canonicalJson(payload)}`);
    if (recomputed !== String(r.entry_hash)) {
      return { ok: false, checked, brokenAtId: id, reason: 'entry_hash_mismatch' };
    }

    checked += 1;
    expectedPrevHash = String(r.entry_hash);
  }

  return { ok: true, checked };
}

export class AuditWriteFailedError extends Error {
  readonly code = 'AUDIT_WRITE_FAILED';
  readonly riskClass: 'low' | 'medium' | 'high';
  readonly causeError: unknown;

  constructor(message: string, riskClass: 'low' | 'medium' | 'high', cause: unknown) {
    super(message);
    this.name = 'AuditWriteFailedError';
    this.riskClass = riskClass;
    this.causeError = cause;
  }
}

let globalAuditFailureCount = 0;
export function getAuditFailureCount(): number {
  return globalAuditFailureCount;
}
export function resetAuditFailureCount(): void {
  globalAuditFailureCount = 0;
}

export interface AuditLoggerOptions {
  db?: AuditDbLike | undefined;
  nowFn?: (() => number) | undefined;
  onWarning?: ((summary: Record<string, unknown>) => void) | undefined;
}

export class AuditLogger {
  private readonly defaultDb: AuditDbLike | undefined;
  private readonly nowFn: () => number;
  private readonly onWarning: ((summary: Record<string, unknown>) => void) | undefined;
  failureCount = 0;

  constructor(options: AuditLoggerOptions = {}) {
    this.defaultDb = options.db;
    this.nowFn = options.nowFn ?? Date.now;
    this.onWarning = options.onWarning;
  }

  record(entry: AuditEntryInput, dbArg?: AuditDbLike): AuditRecordResult {
    const db = dbArg ?? this.defaultDb;
    if (!db) throw new Error('AuditLogger.record requires a database handle');
    execSafe(db, 'BEGIN IMMEDIATE');
    try {
      const rec = insertAuditRowInTransaction(entry, db, this.nowFn());
      execSafe(db, 'COMMIT');
      return rec;
    } catch (err) {
      try { execSafe(db, 'ROLLBACK'); } catch { /* ignore rollback error */ }
      throw err;
    }
  }

  verifyChain(dbArg?: AuditDbLike, opts?: VerifyAuditChainOptions): VerifyAuditChainResult {
    const db = dbArg ?? this.defaultDb;
    if (!db) throw new Error('AuditLogger.verifyChain requires a database handle');
    return verifyAuditChain(db, opts);
  }

  emitAuditFailureWarning(action: string, riskClass: string, err: unknown, extra?: { viaLoggerHook?: boolean }): void {
    globalAuditFailureCount += 1;
    this.failureCount += 1;
    const summary: Record<string, unknown> = {
      level: 'warn',
      event: 'audit_write_failed',
      ts: Date.now(),
      action,
      riskClass,
      errorName: err instanceof Error ? err.name : 'Error',
    };
    if (this.onWarning) {
      try { this.onWarning(summary); } catch { /* ignore */ }
    }
    if (extra?.viaLoggerHook !== true) {
      try {
        process.stderr.write(`${JSON.stringify(summary)}\n`);
      } catch {
        // stderr unavailable
      }
    }
  }
}

export const auditLogger = new AuditLogger();

export function recordAudit(entry: AuditEntryInput, db: AuditDbLike): AuditRecordResult {
  return auditLogger.record(entry, db);
}

export interface RunAuditedMutationInput<T> {
  auditEntry: AuditEntryInput;
  run: (db?: AuditDbLike) => T;
}

export function runAuditedMutation<T>(input: RunAuditedMutationInput<T>, db: AuditDbLike): T {
  const entry = input.auditEntry;
  const riskClass = entry.riskClass ?? 'low';
  execSafe(db, 'BEGIN IMMEDIATE');

  let auditOk = false;
  let auditErr: unknown;
  try {
    insertAuditRowInTransaction(entry, db, Date.now());
    auditOk = true;
  } catch (err) {
    auditErr = err;
  }

  if (!auditOk) {
    try { execSafe(db, 'ROLLBACK'); } catch { /* ignore rollback */ }
    if (riskClass === 'high') {
      // Fail-closed: never invoke business run when high-risk audit failed to write.
      throw new AuditWriteFailedError('High-risk mutation aborted because audit log write failed (fail-closed)', 'high', auditErr);
    }
    // Non-high risk (read / low-risk audit failure): degrade to structured warning + counter, run business logic outside audit tx.
    globalAuditFailureCount += 1;
    auditLogger.failureCount += 1;
    const warnSummary = JSON.stringify({
      level: 'warn',
      event: 'audit_write_failed_degraded',
      ts: Date.now(),
      action: entry.action,
      riskClass,
      errorName: auditErr instanceof Error ? auditErr.name : 'Error',
    });
    try { process.stderr.write(`${warnSummary}\n`); } catch { /* ignore */ }
    return input.run();
  }

  try {
    const result = input.run(db);
    if (result && typeof (result as { then?: unknown }).then === 'function') {
      throw new Error('runAuditedMutation requires a synchronous run callback so business write and audit share one SQLite transaction');
    }
    execSafe(db, 'COMMIT');
    return result;
  } catch (err) {
    try { execSafe(db, 'ROLLBACK'); } catch { /* ignore */ }
    throw err;
  }
}

export function composeRemoteGuards(input: {
  limiter?: { check(key: string, cost?: number, now?: number): { allowed: boolean; remaining: number; retryAfterMs: number }; checkWithChannel?: (i: { key: string; channelKind?: string | undefined; cost?: number | undefined; now?: number | undefined }) => { allowed: boolean; retryAfterMs: number } } | undefined;
  failureTracker?: { isBlocked(key: string, now?: number): boolean; check(key: string, now?: number): { allowed: boolean; retryAfterMs: number }; recordFailure(key: string, now?: number): unknown; recordSuccess(key: string): void; getRetryAfterMs?: ((key: string, now?: number) => number) | undefined } | undefined;
  budget?: { trackFrame(connId: string, bytes: number, now?: number): { action: 'allow' | 'throttle' | 'disconnect'; reason: string } } | undefined;
  audit?: AuditLogger | undefined;
}) {
  return {
    checkRate(inputArgs: { key: string; cost?: number; now?: number; channelKind?: string }): { allowed: boolean; retryAfterMs: number; remaining?: number } {
      const limiter = input.limiter;
      if (!limiter) return { allowed: true, retryAfterMs: 0 };
      if (limiter.checkWithChannel) {
        return limiter.checkWithChannel({ key: inputArgs.key, ...(inputArgs.channelKind !== undefined ? { channelKind: inputArgs.channelKind } : {}), ...(inputArgs.cost !== undefined ? { cost: inputArgs.cost } : {}), ...(inputArgs.now !== undefined ? { now: inputArgs.now } : {}) });
      }
      return limiter.check(inputArgs.key, inputArgs.cost ?? 1, inputArgs.now);
    },
    checkAuthFailureAllowed(key: string, now?: number): { allowed: boolean; retryAfterMs: number } {
      if (!input.failureTracker) return { allowed: true, retryAfterMs: 0 };
      if (input.failureTracker.check) {
        const r = input.failureTracker.check(key, now);
        return { allowed: r.allowed, retryAfterMs: r.retryAfterMs };
      }
      const blocked = input.failureTracker.isBlocked(key, now);
      return { allowed: !blocked, retryAfterMs: blocked && input.failureTracker.getRetryAfterMs ? input.failureTracker.getRetryAfterMs(key, now) : 0 };
    },
    trackWireFrame(connId: string, bytes: number, now?: number): { action: string; reason: string } {
      if (!input.budget) return { action: 'allow', reason: 'budget_not_configured' };
      return input.budget.trackFrame(connId, bytes, now);
    },
    audit: input.audit ?? auditLogger,
  };
}
