import fsp from 'node:fs/promises';
import path from 'node:path';
import crypto from 'node:crypto';
import {
  SessionBundleManifestSchema,
  remapRecordCwdFields,
  type SessionBundleFileEntry,
  type SessionBundleManifest,
  type SessionPathMapping,
} from './session-manifest.js';

export class SessionPackError extends Error {
  readonly code: string;

  constructor(code: string, message: string) {
    super(message);
    this.name = 'SessionPackError';
    this.code = code;
  }
}

export interface PackOmpSessionOptions {
  sessionFilePath: string;
  sourceCwd: string;
  sourceWorkspaceTreeHash?: string | undefined;
  sourceSessionId?: string | undefined;
  assertWriteLeaseReleased: () => Promise<boolean> | boolean;
  outDir: string;
  pathMappings?: SessionPathMapping[] | undefined;
  allowUnreleasedSnapshot?: boolean | undefined;
  ompVersion?: string | undefined;
  extraFiles?: string[] | undefined;
  migrationNonce?: string | undefined;
}

export interface PackOmpSessionResult {
  ok: boolean;
  outDir: string;
  manifestPath: string;
  sessionOutPath: string;
  manifest: SessionBundleManifest & { truncatedTail: boolean };
}

function isSafeRelPath(rel: string): boolean {
  if (!rel || rel.startsWith('/') || rel.includes('\\') || rel.includes('\0') || /^[A-Za-z]:/.test(rel)) return false;
  return rel.split('/').every((s) => s !== '' && s !== '.' && s !== '..' && s !== '.git');
}

async function writeAll(fd: fsp.FileHandle, data: Uint8Array): Promise<void> {
  let off = 0;
  while (off < data.byteLength) {
    const r = await fd.write(data, off, data.byteLength - off, null);
    off += r.bytesWritten;
  }
}

export async function packOmpSession(options: PackOmpSessionOptions): Promise<PackOmpSessionResult> {
  const leaseReleased = await options.assertWriteLeaseReleased();
  if (!leaseReleased && options.allowUnreleasedSnapshot !== true) {
    throw new SessionPackError('SESSION_LEASE_NOT_RELEASED', 'source write lease is not released; refusing to create a dual-writer session pack');
  }

  const srcPath = path.resolve(options.sessionFilePath);
  const st = await fsp.stat(srcPath);
  if (!st.isFile()) throw new SessionPackError('SESSION_FILE_MISSING', `session file does not exist: ${srcPath}`);

  const outDir = path.resolve(options.outDir);
  await fsp.mkdir(outDir, { recursive: true, mode: 0o700 });
  const baseName = path.basename(srcPath);
  const sessionOutPath = path.join(outDir, baseName);

  const mappings = options.pathMappings ?? [];
  let truncatedTail = false;
  const outHash = crypto.createHash('sha256');
  let outSize = 0;

  // Stream raw bytes with bounded carry and immediate per-line disk writes: only current line stays in memory.
  const inFd = await fsp.open(srcPath, 'r');
  const outFd = await fsp.open(sessionOutPath, 'w', 0o600);
  let writeChain: Promise<void> = Promise.resolve();
  const emitLine = (rawLineBuf: Buffer, isLastCandidate: boolean): boolean => {
    const clean = rawLineBuf.byteLength > 0 && rawLineBuf[rawLineBuf.byteLength - 1] === 0x0d
      ? rawLineBuf.subarray(0, rawLineBuf.byteLength - 1)
      : rawLineBuf;
    const text = clean.toString('utf8');
    if (text.trim() === '') return true;
    let parsed: unknown;
    try {
      parsed = JSON.parse(text);
    } catch {
      if (isLastCandidate) return false;
      throw new SessionPackError('CORRUPT_JSONL_LINE', 'session JSONL contains non-JSON line in the middle of file');
    }
    const outLine = mappings.length > 0
      ? Buffer.from(JSON.stringify(remapRecordCwdFields(parsed, mappings)) + '\n', 'utf8')
      : Buffer.from(text + '\n', 'utf8');
    writeChain = writeChain.then(async () => {
      outHash.update(outLine);
      outSize += outLine.byteLength;
      await writeAll(outFd, outLine);
    });
    return true;
  };

  try {
    const CHUNK = 64 * 1024;
    const buf = Buffer.allocUnsafe(CHUNK);
    let carry: Buffer = Buffer.alloc(0);

    for (;;) {
      const { bytesRead } = await inFd.read(buf, 0, CHUNK, null);
      if (bytesRead === 0) break;
      const chunk = Buffer.from(buf.subarray(0, bytesRead));
      carry = carry.byteLength === 0 ? chunk : Buffer.concat([carry, chunk]);

      for (;;) {
        const nl = carry.indexOf(0x0a);
        if (nl < 0) break;
        const lineBuf = Buffer.from(carry.subarray(0, nl));
        carry = carry.subarray(nl + 1);
        emitLine(lineBuf, false);
      }
    }

    if (carry.byteLength > 0) {
      const kept = emitLine(carry, true);
      if (!kept) truncatedTail = true;
    }

    await writeChain;
  } finally {
    await inFd.close();
    await outFd.close();
  }

  const files: SessionBundleFileEntry[] = [{
    relPath: baseName,
    sha256: outHash.digest('hex'),
    sizeBytes: outSize,
  }];

  // Optional extra session state files from the same directory (e.g. metadata sidecars).
  for (const extraRel of options.extraFiles ?? []) {
    if (!isSafeRelPath(extraRel)) throw new SessionPackError('INVALID_EXTRA_FILE', `unsafe extra session file path: ${extraRel}`);
    const extraAbs = path.resolve(path.dirname(srcPath), extraRel);
    const extraData = await fsp.readFile(extraAbs);
    const destAbs = path.join(outDir, extraRel);
    if (!destAbs.startsWith(outDir + path.sep)) throw new SessionPackError('INVALID_EXTRA_FILE', `extra file escapes outDir: ${extraRel}`);
    await fsp.mkdir(path.dirname(destAbs), { recursive: true });
    await fsp.writeFile(destAbs, extraData, { mode: 0o600 });
    files.push({ relPath: extraRel, sha256: crypto.createHash('sha256').update(extraData).digest('hex'), sizeBytes: extraData.byteLength });
  }

  const manifest: SessionBundleManifest = SessionBundleManifestSchema.parse({
    schemaVersion: 1,
    harnessKind: 'omp',
    sourceSessionId: options.sourceSessionId ?? path.basename(baseName, '.jsonl'),
    sourceCwd: options.sourceCwd,
    ...(options.sourceWorkspaceTreeHash !== undefined ? { sourceWorkspaceTreeHash: options.sourceWorkspaceTreeHash } : {}),
    files: files.sort((a, b) => a.relPath.localeCompare(b.relPath)),
    ...(options.ompVersion !== undefined ? { ompVersion: options.ompVersion } : {}),
    packedAt: Date.now(),
    sourceLeaseReleased: Boolean(leaseReleased),
    migrationNonce: options.migrationNonce ?? crypto.randomBytes(16).toString('hex'),
    truncatedTail,
    ...(mappings.length > 0 ? { pathMappings: mappings } : {}),
  });

  const manifestPath = path.join(outDir, 'session-manifest.json');
  await fsp.writeFile(manifestPath, `${JSON.stringify(manifest, null, 2)}\n`, { mode: 0o600 });
  return { ok: true, outDir, manifestPath, sessionOutPath, manifest: { ...manifest, truncatedTail } };
}

export interface UnpackOmpSessionOptions {
  bundleDir?: string | undefined;
  manifestPath?: string | undefined;
  targetDir: string;
  targetCwd?: string | undefined;
}

export async function unpackOmpSession(options: UnpackOmpSessionOptions): Promise<{
  ok: boolean;
  targetDir: string;
  sessionFilePath: string;
  manifest: SessionBundleManifest;
  verifiedFiles: Array<{ relPath: string; sha256: string }>;
}> {
  const manifestPath = path.resolve(options.manifestPath ?? path.join(options.bundleDir!, 'session-manifest.json'));
  const raw = JSON.parse(await fsp.readFile(manifestPath, 'utf8')) as unknown;
  const manifest = SessionBundleManifestSchema.parse(raw);

  if (!manifest.sourceLeaseReleased) {
    throw new SessionPackError('SOURCE_LEASE_NOT_RELEASED', 'manifest marks sourceLeaseReleased=false; refusing writable resume on target');
  }

  const targetDir = path.resolve(options.targetDir);
  await fsp.mkdir(targetDir, { recursive: true, mode: 0o700 });
  const sourceDir = path.dirname(manifestPath);
  const verifiedFiles: Array<{ relPath: string; sha256: string }> = [];

  for (const f of manifest.files) {
    if (!isSafeRelPath(f.relPath)) throw new SessionPackError('UNSAFE_SESSION_PATH', `unsafe relPath in session manifest: ${f.relPath}`);
    const src = path.join(sourceDir, f.relPath);
    const data = await fsp.readFile(src);
    if (data.byteLength !== f.sizeBytes) {
      throw new SessionPackError('SESSION_FILE_SIZE_MISMATCH', `file ${f.relPath} size mismatch`);
    }
    const actualSha = crypto.createHash('sha256').update(data).digest('hex');
    if (actualSha !== f.sha256) {
      throw new SessionPackError('SESSION_FILE_SHA256_MISMATCH', `file ${f.relPath} sha256 mismatch`);
    }
    const dest = path.resolve(targetDir, f.relPath);
    if (!dest.startsWith(targetDir + path.sep)) throw new SessionPackError('UNSAFE_SESSION_PATH', `target path escapes targetDir: ${f.relPath}`);
    await fsp.mkdir(path.dirname(dest), { recursive: true });
    await fsp.writeFile(dest, data, { mode: 0o600 });
    verifiedFiles.push({ relPath: f.relPath, sha256: actualSha });
  }

  const firstSession = manifest.files[0];
  return {
    ok: true,
    targetDir,
    sessionFilePath: path.join(targetDir, firstSession.relPath),
    manifest,
    verifiedFiles,
  };
}
