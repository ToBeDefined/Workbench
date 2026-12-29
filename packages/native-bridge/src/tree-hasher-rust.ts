import path from 'node:path';
import { SidecarClient } from './sidecar-client.js';
import { TreeHashResultSchema } from './types.js';
import type { TreeHashResult, TreeHasher } from './types.js';
import { computeTreeHash as computeTreeHashTs } from './tree-hasher-ts.js';

export interface TreeHashRustOptions {
  excludes?: string[] | undefined;
  objectFormat?: 'sha1' | 'sha256' | undefined;
  writeObjects?: boolean | undefined;
  verifyGit?: boolean | undefined;
  timeoutMs?: number | undefined;
}

export type AccelerationMode = 'auto' | 'required' | 'off';

export interface TreeHashEngineResult extends TreeHashResult {
  _engine: 'rust' | 'ts-fallback';
  reason?: string;
}

export class RustTreeHashError extends Error {
  readonly code = 'RUST_TREE_HASH_FAILED';
  readonly reasonCode: string | undefined;
  constructor(message: string, reasonCode?: string) {
    super(message);
    this.name = 'RustTreeHashError';
    if (reasonCode !== undefined) this.reasonCode = reasonCode;
  }
}

const pool = new Map<string, SidecarClient>();

function clientFor(sidecarPath: string, timeoutMs: number): SidecarClient {
  let c = pool.get(sidecarPath);
  if (!c) {
    c = new SidecarClient({ binaryPath: sidecarPath, requestTimeoutMs: timeoutMs, crashThreshold: 3 });
    pool.set(sidecarPath, c);
  }
  return c;
}

export function nativeAccelerationMode(env: Record<string, string | undefined> = process.env): AccelerationMode {
  const raw = String(env.WB_NATIVE_ACCELERATION ?? 'auto').trim().toLowerCase();
  if (raw === 'required' || raw === 'off') return raw;
  return 'auto';
}

export async function computeTreeHashViaRust(
  sidecarPath: string,
  worktree: string,
  opts: TreeHashRustOptions = {},
): Promise<TreeHashResult> {
  const timeoutMs = opts.timeoutMs ?? 30_000;
  const client = clientFor(sidecarPath, timeoutMs);
  const params: Record<string, unknown> = {
    worktree: path.resolve(worktree),
    objectFormat: opts.objectFormat ?? 'sha1',
    verifyGit: opts.verifyGit !== false,
  };
  if (opts.excludes !== undefined) params.excludes = opts.excludes;
  if (opts.writeObjects !== undefined) params.writeObjects = opts.writeObjects;

  const resp = await client.request('tree.compute', params, { timeoutMs });
  const raw = resp.result as Record<string, unknown> | undefined;
  if (!raw || typeof raw !== 'object') {
    throw new RustTreeHashError('Invalid response from tree.compute sidecar');
  }
  if (typeof raw.error === 'string') {
    throw new RustTreeHashError(raw.error, typeof raw.reasonCode === 'string' ? raw.reasonCode : undefined);
  }
  return TreeHashResultSchema.parse({ treeOid: raw.treeOid, fileCount: raw.fileCount });
}

export async function computeTreeHashWithEngine(
  sidecarPath: string,
  worktree: string,
  opts: TreeHashRustOptions & { env?: Record<string, string | undefined> } = {},
): Promise<TreeHashEngineResult> {
  const mode = nativeAccelerationMode(opts.env ?? process.env);
  if (mode === 'off') {
    const r = await computeTreeHashTs(path.resolve(worktree));
    return { ...r, _engine: 'ts-fallback', reason: 'acceleration_off' };
  }
  try {
    const r = await computeTreeHashViaRust(sidecarPath, worktree, opts);
    return { ...r, _engine: 'rust' };
  } catch (err) {
    const msg = err instanceof Error ? err.message : String(err);
    if (mode === 'required') {
      throw new RustTreeHashError(`WB_NATIVE_ACCELERATION=required but Rust tree-hash failed: ${msg}`, 'native_required_but_failed');
    }
    const ts = await computeTreeHashTs(path.resolve(worktree));
    return { ...ts, _engine: 'ts-fallback', reason: msg.slice(0, 240) };
  }
}

export class RustTreeHasher implements TreeHasher {
  readonly sidecarPath: string;
  constructor(sidecarPath: string) {
    this.sidecarPath = sidecarPath;
  }

  async computeTreeHash(worktree: string): Promise<TreeHashResult> {
    const r = await computeTreeHashWithEngine(this.sidecarPath, worktree);
    return { treeOid: r.treeOid, fileCount: r.fileCount };
  }
}

export async function closeTreeHashPool(): Promise<void> {
  const all = Array.from(pool.values());
  pool.clear();
  await Promise.all(all.map((c) => c.close().catch(() => undefined)));
}
