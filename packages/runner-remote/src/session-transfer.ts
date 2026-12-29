import fsp from 'node:fs/promises';
import path from 'node:path';
import crypto from 'node:crypto';
import type { DatabaseSync } from 'node:sqlite';
import type { RunnerSessionHost } from './session-host.js';
import type { RunnerReceiptStore } from './receipts.js';

export interface TransferManifestFile {
  relPath: string;
  sha256: string;
  sizeBytes: number;
}

export interface TransferBundleManifest {
  schemaVersion: 1;
  harnessKind: 'omp';
  sourceSessionId: string;
  sourceCwd: string;
  files: TransferManifestFile[];
  packedAt: number;
  sourceLeaseReleased: boolean;
  migrationNonce: string;
  truncatedTail?: boolean;
  sourceWorkspaceTreeHash?: string;
  [key: string]: unknown;
}

export interface PackSessionPortInput {
  sessionFilePath: string;
  sourceCwd: string;
  sourceWorkspaceTreeHash?: string | undefined;
  sourceSessionId?: string | undefined;
  assertWriteLeaseReleased: () => Promise<boolean> | boolean;
  outDir: string;
  pathMappings?: Array<{ from: string; to: string }> | undefined;
  ompVersion?: string | undefined;
}

export interface PackSessionPortResult {
  ok: boolean;
  outDir: string;
  manifestPath: string;
  sessionOutPath: string;
  manifest: TransferBundleManifest;
}

export interface UnpackSessionPortResult {
  ok: boolean;
  targetDir: string;
  sessionFilePath: string;
  manifest: TransferBundleManifest;
  verifiedFiles: Array<{ relPath: string; sha256: string }>;
}

export class SessionMovedError extends Error {
  readonly code = 'SESSION_MOVED';
  readonly targetRunnerId: string;

  constructor(bindingId: string, targetRunnerId: string) {
    super(`SESSION_MOVED: binding ${bindingId} has been migrated to runner ${targetRunnerId}`);
    this.name = 'SessionMovedError';
    this.targetRunnerId = targetRunnerId;
  }
}

export class SessionTransferError extends Error {
  readonly code: string;

  constructor(code: string, message: string) {
    super(message);
    this.name = 'SessionTransferError';
    this.code = code;
  }
}

export interface RunnerSessionTransferOptions {
  sessionHost: RunnerSessionHost;
  packSession?: ((input: PackSessionPortInput) => Promise<PackSessionPortResult>) | undefined;
  unpackSession?: ((input: { bundleDir?: string; manifestPath?: string; targetDir: string; targetCwd?: string }) => Promise<UnpackSessionPortResult>) | undefined;
  receipts?: RunnerReceiptStore | undefined;
  db?: DatabaseSync | undefined;
  leaseManager?: {
    releaseWriteLease?: ((bindingId: string) => Promise<boolean> | boolean) | undefined;
    isWriteLeaseReleased?: ((bindingId: string) => Promise<boolean> | boolean) | undefined;
  } | undefined;
  sendBundle?: ((targetRunnerId: string, bundle: PackSessionPortResult) => Promise<void> | void) | undefined;
}

export interface MovedBindingMark {
  movedTo: { runnerId: string; migrationNonce: string };
  markedAt: number;
}

function assertSafeRel(rel: string): void {
  if (!rel || rel.startsWith('/') || rel.includes('\\') || rel.includes('\0') || /^[A-Za-z]:/.test(rel)) {
    throw new SessionTransferError('UNSAFE_SESSION_PATH', `unsafe relPath: ${rel}`);
  }
  if (rel.split('/').some((s) => s === '' || s === '.' || s === '..' || s === '.git')) {
    throw new SessionTransferError('UNSAFE_SESSION_PATH', `unsafe relPath segment: ${rel}`);
  }
}

export class RunnerSessionTransfer {
  private readonly host: RunnerSessionHost;
  private readonly opts: RunnerSessionTransferOptions;
  private readonly db: DatabaseSync | undefined;
  private readonly memoryMarks = new Map<string, MovedBindingMark>();
  private readonly origHandleMessage: RunnerSessionHost['handleMessage'];

  constructor(options: RunnerSessionTransferOptions) {
    this.opts = options;
    this.host = options.sessionHost;
    this.db = options.db ?? options.receipts?.db;

    if (this.db) {
      this.db.exec(`
        CREATE TABLE IF NOT EXISTS runner_moved_bindings (
          binding_id TEXT PRIMARY KEY,
          target_runner_id TEXT NOT NULL,
          migration_nonce TEXT NOT NULL,
          marked_at INTEGER NOT NULL
        );
      `);
    }

    // Intercept source-side sessionHost.handleMessage so writes to moved bindings always fail with SESSION_MOVED
    // without waking or dispatching to any local session.
    this.origHandleMessage = this.host.handleMessage.bind(this.host);
    (this.host as unknown as { handleMessage: (raw: unknown) => Promise<unknown> }).handleMessage = async (raw: unknown) => {
      const r = raw as { type?: string; bindingId?: string; generation?: number; callId?: string } | null;
      if (r && typeof r === 'object' && (r.type === 'session.send' || r.type === 'session.steer') && r.bindingId) {
        const mark = this.getMovedMark(r.bindingId);
        if (mark) {
          const ackType = r.type === 'session.send' ? 'session.send_ack' : 'session.steer_ack';
          try {
            this.sendToControlIfAvailable({
              type: ackType,
              callId: String(r.callId ?? `moved-${Date.now()}`),
              bindingId: r.bindingId,
              generation: r.generation ?? 1,
              ok: false,
              error: { code: 'SESSION_MOVED', message: `binding ${r.bindingId} moved to ${mark.movedTo.runnerId}` },
            });
          } catch { /* ignore channel errors */ }
          throw new SessionMovedError(r.bindingId, mark.movedTo.runnerId);
        }
      }
      return this.origHandleMessage(raw);
    };
  }

  private hostSendFrame: ((frame: Record<string, unknown>) => void) | undefined;

  attachControlSender(sender: (frame: Record<string, unknown>) => void): void {
    this.hostSendFrame = sender;
  }

  private sendToControlIfAvailable(frame: Record<string, unknown>): void {
    if (this.hostSendFrame) {
      this.hostSendFrame(frame);
      return;
    }
    // RunnerSessionHost keeps its configured emitter in private opts; call emit via a non-invasive send RPC is internal.
    const hostAny = this.host as unknown as { emit?: (f: unknown) => void };
    if (typeof hostAny.emit === 'function') hostAny.emit(frame);
  }

  isBindingMoved(bindingId: string): boolean {
    return this.getMovedMark(bindingId) !== undefined;
  }

  getMovedMark(bindingId: string): MovedBindingMark | undefined {
    if (this.db) {
      const row = this.db.prepare('SELECT target_runner_id, migration_nonce, marked_at FROM runner_moved_bindings WHERE binding_id = ?').get(bindingId) as { target_runner_id?: string; migration_nonce?: string; marked_at?: number } | undefined;
      if (row && row.target_runner_id) {
        return {
          movedTo: { runnerId: String(row.target_runner_id), migrationNonce: String(row.migration_nonce) },
          markedAt: Number(row.marked_at ?? 0),
        };
      }
    }
    return this.memoryMarks.get(bindingId);
  }

  private markMoved(bindingId: string, targetRunnerId: string, nonce: string): void {
    const mark: MovedBindingMark = { movedTo: { runnerId: targetRunnerId, migrationNonce: nonce }, markedAt: Date.now() };
    this.memoryMarks.set(bindingId, mark);
    if (this.db) {
      this.db.prepare(`
        INSERT INTO runner_moved_bindings (binding_id, target_runner_id, migration_nonce, marked_at)
        VALUES (?, ?, ?, ?)
        ON CONFLICT(binding_id) DO UPDATE SET target_runner_id = excluded.target_runner_id, migration_nonce = excluded.migration_nonce, marked_at = excluded.marked_at
      `).run(bindingId, targetRunnerId, nonce, mark.markedAt);
    }
  }

  /**
   * Strict serial handoff on source: interrupt settle -> close local handle -> release & assert lease -> pack -> persist moved mark -> send.
   */
  async prepareHandoff(input: {
    bindingId: string;
    targetRunnerId: string;
    sessionFilePath: string;
    sourceCwd: string;
    outDir: string;
    sourceSessionId?: string;
    sourceWorkspaceTreeHash?: string;
    pathMappings?: Array<{ from: string; to: string }>;
    ompVersion?: string;
    assertWriteLeaseReleased?: () => Promise<boolean> | boolean;
  }): Promise<PackSessionPortResult & { movedMark: MovedBindingMark }> {
    const { bindingId, targetRunnerId } = input;
    if (this.isBindingMoved(bindingId)) {
      const existing = this.getMovedMark(bindingId)!;
      throw new SessionMovedError(bindingId, existing.movedTo.runnerId);
    }

    const gen = this.host.getRunnerGeneration();

    // Step 1: interrupt and await settle.
    await this.origHandleMessage({
      type: 'session.interrupt',
      callId: `handoff-int-${bindingId}-${Date.now()}`,
      bindingId,
      generation: gen,
      reason: `handoff to ${targetRunnerId}`,
    });

    // Step 2: close local handle & writer.
    await this.host.closeBinding(bindingId, `handoff_to_${targetRunnerId}`);

    // Step 3: release write lease and verify release.
    if (this.opts.leaseManager?.releaseWriteLease) {
      await this.opts.leaseManager.releaseWriteLease(bindingId);
    }
    const leaseCheck = input.assertWriteLeaseReleased
      ?? (this.opts.leaseManager?.isWriteLeaseReleased ? () => this.opts.leaseManager!.isWriteLeaseReleased!(bindingId) : async () => true);

    const released = await leaseCheck();
    if (!released) {
      throw new SessionTransferError('SESSION_LEASE_NOT_RELEASED', `write lease for binding ${bindingId} not released after close; aborting handoff`);
    }

    // Step 4: pack session bundle.
    const packer = this.opts.packSession ?? defaultLocalPackSession;
    const packed = await packer({
      sessionFilePath: input.sessionFilePath,
      sourceCwd: input.sourceCwd,
      ...(input.sourceWorkspaceTreeHash !== undefined ? { sourceWorkspaceTreeHash: input.sourceWorkspaceTreeHash } : {}),
      ...(input.sourceSessionId !== undefined ? { sourceSessionId: input.sourceSessionId } : {}),
      assertWriteLeaseReleased: leaseCheck,
      outDir: input.outDir,
      ...(input.pathMappings !== undefined ? { pathMappings: input.pathMappings } : {}),
      ...(input.ompVersion !== undefined ? { ompVersion: input.ompVersion } : {}),
    });

    // Step 5: persist moved marker BEFORE target is allowed to resume writes (strict handoff, no dual active writers).
    this.markMoved(bindingId, targetRunnerId, packed.manifest.migrationNonce);
    // Notify Control-side remote handle with explicit SESSION_MOVED close code (not generic closed).
    this.sendToControlIfAvailable({
      type: 'session.closed',
      bindingId,
      generation: this.host.getRunnerGeneration(),
      reason: 'moved',
      code: 'SESSION_MOVED',
      detail: `migrated to runner ${targetRunnerId}`,
    });

    // Step 6: transfer bundle to target.
    if (this.opts.sendBundle) {
      await this.opts.sendBundle(targetRunnerId, packed);
    }

    return { ...packed, movedMark: this.getMovedMark(bindingId)! };
  }

  /**
   * Target side: unpack safely -> verify sha256 per file -> require sourceLeaseReleased -> open target binding via SessionHost.
   */
  async acceptHandoff(input: {
    bundleDir?: string;
    manifestPath?: string;
    targetStateDir: string;
    targetWorkspaceCwd: string;
    targetBindingId?: string;
    driverKind?: string;
  }): Promise<{ ok: boolean; bindingId: string; sessionFilePath: string; manifest: TransferBundleManifest }> {
    const unpacker = this.opts.unpackSession ?? defaultLocalUnpackSession;
    const unpacked = await unpacker({
      ...(input.bundleDir !== undefined ? { bundleDir: input.bundleDir } : {}),
      ...(input.manifestPath !== undefined ? { manifestPath: input.manifestPath } : {}),
      targetDir: input.targetStateDir,
      targetCwd: input.targetWorkspaceCwd,
    });

    if (!unpacked.manifest.sourceLeaseReleased) {
      throw new SessionTransferError('SOURCE_LEASE_NOT_RELEASED', 'refusing target resume because manifest.sourceLeaseReleased is false');
    }

    const targetBindingId = input.targetBindingId ?? `migrated-${unpacked.manifest.migrationNonce.slice(0, 12)}`;
    if (this.isBindingMoved(targetBindingId)) {
      throw new SessionMovedError(targetBindingId, this.getMovedMark(targetBindingId)!.movedTo.runnerId);
    }

    await this.origHandleMessage({
      type: 'session.open',
      callId: `accept-handoff-${targetBindingId}`,
      bindingId: targetBindingId,
      generation: this.host.getRunnerGeneration(),
      driverKind: input.driverKind ?? 'omp-rpc',
      sessionSpec: {
        cwd: input.targetWorkspaceCwd,
        resumeSessionFile: unpacked.sessionFilePath,
        resumeSessionPath: unpacked.sessionFilePath,
        resumeSessionId: unpacked.manifest.sourceSessionId,
        metadata: {
          migratedFromSessionId: unpacked.manifest.sourceSessionId,
          migrationNonce: unpacked.manifest.migrationNonce,
          sourceWorkspaceTreeHash: unpacked.manifest.sourceWorkspaceTreeHash,
        },
      },
    });

    const stats = this.host.getBindingStats(targetBindingId);
    if (!stats || stats.closed) {
      throw new SessionTransferError('TARGET_OPEN_FAILED', `target session host did not open binding ${targetBindingId}`);
    }

    return {
      ok: true,
      bindingId: targetBindingId,
      sessionFilePath: unpacked.sessionFilePath,
      manifest: unpacked.manifest,
    };
  }
}

// Default self-contained pack/unpack fallbacks (used when context Port is not explicitly injected).
async function defaultLocalPackSession(input: PackSessionPortInput): Promise<PackSessionPortResult> {
  const released = await input.assertWriteLeaseReleased();
  if (!released) throw new SessionTransferError('SESSION_LEASE_NOT_RELEASED', 'write lease not released');
  await fsp.mkdir(input.outDir, { recursive: true, mode: 0o700 });
  const base = path.basename(input.sessionFilePath);
  const raw = await fsp.readFile(input.sessionFilePath);
  const lastNl = raw.lastIndexOf(0x0a);
  let complete = lastNl >= 0 ? raw.subarray(0, lastNl + 1) : Buffer.alloc(0);
  const tail = raw.subarray(Math.max(0, lastNl + 1));
  let truncatedTail = false;
  if (tail.byteLength > 0) {
    try { JSON.parse(tail.toString('utf8')); complete = Buffer.concat([complete, tail, Buffer.from('\n')]); } catch { truncatedTail = true; }
  }

  const lines = complete.toString('utf8').split('\n').filter((l) => l.trim().length > 0);
  const outLines: string[] = [];
  for (const line of lines) {
    const obj = JSON.parse(line) as Record<string, unknown>;
    if (input.pathMappings && typeof obj.cwd === 'string') {
      let cwdVal = obj.cwd;
      for (const m of input.pathMappings) {
        const from = m.from.replace(/\/+$/, '');
        if (cwdVal === from || cwdVal.startsWith(from + '/')) {
          cwdVal = m.to.replace(/\/+$/, '') + cwdVal.slice(from.length);
          break;
        }
      }
      obj.cwd = cwdVal;
    }
    outLines.push(JSON.stringify(obj));
  }
  const outBuf = Buffer.from(outLines.map((l) => l + '\n').join(''), 'utf8');
  const outPath = path.join(input.outDir, base);
  await fsp.writeFile(outPath, outBuf, { mode: 0o600 });
  const manifest: TransferBundleManifest = {
    schemaVersion: 1,
    harnessKind: 'omp',
    sourceSessionId: input.sourceSessionId ?? path.basename(base, '.jsonl'),
    sourceCwd: input.sourceCwd,
    files: [{ relPath: base, sha256: crypto.createHash('sha256').update(outBuf).digest('hex'), sizeBytes: outBuf.byteLength }],
    packedAt: Date.now(),
    sourceLeaseReleased: true,
    migrationNonce: crypto.randomBytes(16).toString('hex'),
    truncatedTail,
    ...(input.sourceWorkspaceTreeHash !== undefined ? { sourceWorkspaceTreeHash: input.sourceWorkspaceTreeHash } : {}),
  };
  const manifestPath = path.join(input.outDir, 'session-manifest.json');
  await fsp.writeFile(manifestPath, JSON.stringify(manifest, null, 2) + '\n', { mode: 0o600 });
  return { ok: true, outDir: input.outDir, manifestPath, sessionOutPath: outPath, manifest };
}

async function defaultLocalUnpackSession(input: { bundleDir?: string; manifestPath?: string; targetDir: string }): Promise<UnpackSessionPortResult> {
  const manifestPath = path.resolve(input.manifestPath ?? path.join(input.bundleDir!, 'session-manifest.json'));
  const manifest = JSON.parse(await fsp.readFile(manifestPath, 'utf8')) as TransferBundleManifest;
  await fsp.mkdir(input.targetDir, { recursive: true, mode: 0o700 });
  const srcDir = path.dirname(manifestPath);
  const verifiedFiles: Array<{ relPath: string; sha256: string }> = [];
  for (const f of manifest.files) {
    assertSafeRel(f.relPath);
    const data = await fsp.readFile(path.join(srcDir, f.relPath));
    const sha = crypto.createHash('sha256').update(data).digest('hex');
    if (sha !== f.sha256 || data.byteLength !== f.sizeBytes) throw new SessionTransferError('SESSION_HASH_MISMATCH', `hash mismatch for ${f.relPath}`);
    const dest = path.resolve(input.targetDir, f.relPath);
    if (!dest.startsWith(path.resolve(input.targetDir) + path.sep)) throw new SessionTransferError('UNSAFE_SESSION_PATH', 'escapes targetDir');
    await fsp.writeFile(dest, data, { mode: 0o600 });
    verifiedFiles.push({ relPath: f.relPath, sha256: sha });
  }
  return { ok: true, targetDir: input.targetDir, sessionFilePath: path.join(input.targetDir, manifest.files[0].relPath), manifest, verifiedFiles };
}

export function createRunnerSessionTransfer(options: RunnerSessionTransferOptions): RunnerSessionTransfer {
  return new RunnerSessionTransfer(options);
}
