import fs from 'node:fs';
import path from 'node:path';
import { randomBytes, createHash } from 'node:crypto';
import type { PolicyDecision, PolicyRequest } from '@wb/contracts/policy';
import type { AutonomyProfile } from '@wb/contracts/task';
import { checkFsPolicy, type HostPolicyEnginePort } from './policy-gate.js';
import {
  isPathContainedWithin,
  realRootsForMode,
  sessionCwdOf,
  validatePathInRoots,
  type RootSetInput,
} from './paths.js';

export interface RpcErrorShape {
  code: number;
  message: string;
  data?: Record<string, unknown>;
}

export type RpcReply = {
  result?: unknown;
  error?: RpcErrorShape;
};

export interface WriteSnapshot {
  sessionId: string;
  path: string;
  resolvedPath: string;
  existedBefore: boolean;
  oldText: string | null;
  newText: string;
  previousSha256?: string;
  newSha256: string;
  sizeBytes: number;
  diffBlock: { type: 'diff'; path: string; oldText: string | null; newText: string };
}

export interface ReadSnapshot {
  sessionId: string;
  resolvedPath: string;
  line?: number;
  limit?: number;
  totalLines: number;
  returnedBytes: number;
  sizeBytes: number;
}

export interface HandleFsContext {
  rootSet: RootSetInput;
  policy?: HostPolicyEnginePort;
  sessionId: string;
  baseCwd?: string;
  autonomyProfile?: AutonomyProfile;
  protectedPaths?: readonly string[];
  approveAsk?: (decision: PolicyDecision, request: PolicyRequest) => boolean | Promise<boolean>;
  maxFileBytes?: number;
  maxWriteBytes?: number;
  maxOutputBytes?: number;
  maxBackupBytes?: number;
  caseInsensitive?: boolean;
  onWriteSnapshot?: (snapshot: WriteSnapshot) => void;
}

const DEFAULT_MAX_FILE_BYTES = 8 * 1024 * 1024;
const DEFAULT_MAX_SCAN_BYTES = 32 * 1024 * 1024;
const DEFAULT_MAX_WRITE_BYTES = 16 * 1024 * 1024;
const DEFAULT_MAX_OUTPUT_BYTES = 512 * 1024;
const DEFAULT_MAX_BACKUP_BYTES = 8 * 1024 * 1024;

export function makeRpcError(
  code: number,
  message: string,
  domainCode: string,
  reasonCode: string,
  details?: Record<string, unknown>,
): RpcErrorShape {
  return {
    code,
    message: message.slice(0, 600),
    data: {
      domainCode,
      reasonCode,
      ...(details ? { details } : {}),
    },
  };
}

function invalidParams(reasonCode: string, message: string): RpcErrorShape {
  return makeRpcError(-32602, message, 'INVALID_PARAMS', reasonCode);
}

function policyDenied(reasonCode: string, message: string): RpcErrorShape {
  return makeRpcError(-32000, message, 'POLICY_DENIED', reasonCode);
}

function sanitizeExceptionMessage(err: unknown): string {
  const raw = err instanceof Error ? err.message : String(err);
  return raw
    .replace(/sk-[A-Za-z0-9_-]{6,}/g, '<redacted>')
    .replace(/glpat-[A-Za-z0-9_-]{8,}/g, '<redacted>')
    .replace(/\beyJ[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{6,}\b/g, '<redacted>')
    .slice(0, 300);
}

function isRecord(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

function sha256Hex(text: string): string {
  return createHash('sha256').update(Buffer.from(text, 'utf8')).digest('hex');
}

export interface FsReadOk {
  ok: true;
  result: { content: string };
  snapshot: ReadSnapshot;
}

export interface FsWriteOk {
  ok: true;
  result: Record<string, never>;
  snapshot: WriteSnapshot;
}

export interface FsFail {
  ok: false;
  error: RpcErrorShape;
}

export async function readTextFile(params: unknown, ctx: HandleFsContext): Promise<FsReadOk | FsFail> {
  if (!isRecord(params)) return { ok: false, error: invalidParams('params_must_be_object', 'params must be an object') };
  if (params.sessionId !== undefined && params.sessionId !== ctx.sessionId) {
    return { ok: false, error: invalidParams('session_id_mismatch', 'params.sessionId does not match host session') };
  }
  if (typeof params.path !== 'string') return { ok: false, error: invalidParams('path_required', 'params.path must be a string') };

  const line = params.line;
  const limit = params.limit;
  if (line !== undefined && (typeof line !== 'number' || !Number.isInteger(line) || line < 1)) {
    return { ok: false, error: invalidParams('invalid_line', 'line must be a positive integer (1-based)') };
  }
  if (limit !== undefined && (typeof limit !== 'number' || !Number.isInteger(limit) || limit < 1)) {
    return { ok: false, error: invalidParams('invalid_limit', 'limit must be a positive integer') };
  }

  const ciOpt = ctx.caseInsensitive !== undefined ? { caseInsensitive: ctx.caseInsensitive } : {};
  const check = validatePathInRoots(params.path, ctx.rootSet, { mode: 'read', mustExist: true, ...ciOpt });
  if (!check.ok) {
    if (check.reasonCode === 'path_not_found') {
      return { ok: false, error: makeRpcError(-32000, check.message, 'NOT_FOUND', check.reasonCode) };
    }
    return { ok: false, error: policyDenied(check.reasonCode, check.message) };
  }

  const openPath = check.openPath;
  const baseCwd = ctx.baseCwd ?? sessionCwdOf(ctx.rootSet);
  const pol = await checkFsPolicy({
    mode: 'read',
    resolvedPath: check.resolvedPath,
    rootSet: ctx.rootSet,
    sessionId: ctx.sessionId,
    ...(ctx.policy !== undefined ? { policy: ctx.policy } : {}),
    ...(ctx.protectedPaths !== undefined ? { protectedPaths: ctx.protectedPaths } : {}),
    ...(baseCwd !== undefined ? { baseCwd } : {}),
    ...(ctx.autonomyProfile !== undefined ? { autonomyProfile: ctx.autonomyProfile } : {}),
    ...(ctx.approveAsk !== undefined ? { approveAsk: ctx.approveAsk } : {}),
  });
  if (!pol.allowed) return { ok: false, error: policyDenied(pol.reasonCode, pol.message) };

  const maxFileBytes = ctx.maxFileBytes ?? DEFAULT_MAX_FILE_BYTES;
  const maxOutputBytes = ctx.maxOutputBytes ?? DEFAULT_MAX_OUTPUT_BYTES;
  const isRanged = line !== undefined || limit !== undefined;

  let fd: number | undefined;
  try {
    try {
      fd = fs.openSync(openPath, fs.constants.O_RDONLY | (fs.constants.O_NOFOLLOW ?? 0));
    } catch (err) {
      const code = (err as NodeJS.ErrnoException).code;
      if (code === 'ELOOP') return { ok: false, error: policyDenied('symlink_leaf_rejected', 'refusing to open symlink leaf (O_NOFOLLOW)') };
      if (code === 'ENOENT') return { ok: false, error: makeRpcError(-32000, 'file not found', 'NOT_FOUND', 'path_not_found') };
      if (code === 'EACCES' || code === 'EPERM') return { ok: false, error: policyDenied('file_permission_denied', 'OS denied read permission on file') };
      return { ok: false, error: makeRpcError(-32000, 'unable to open file for reading', 'INTERNAL_ERROR', 'open_failed') };
    }

    const st = fs.fstatSync(fd);
    if (!st.isFile()) return { ok: false, error: invalidParams('not_regular_file', 'target is not a regular file') };

    const namedStat = fs.statSync(openPath);
    if (namedStat.ino !== st.ino || namedStat.dev !== st.dev) {
      return { ok: false, error: policyDenied('file_changed_during_open', 'file identity changed during open (possible race) — rejected') };
    }

    const cap = isRanged ? Math.max(maxFileBytes, DEFAULT_MAX_SCAN_BYTES) : maxFileBytes;
    if (!isRanged && st.size > maxFileBytes) {
      return {
        ok: false,
        error: makeRpcError(-32000, `file size ${st.size} bytes exceeds maxFileBytes ${maxFileBytes}; supply line/limit to read a slice`, 'FRAME_TOO_LARGE', 'file_too_large', {
          sizeBytes: st.size,
          maxFileBytes,
        }),
      };
    }
    if (st.size > cap) {
      return {
        ok: false,
        error: makeRpcError(-32000, `file size ${st.size} exceeds maximum scannable bytes ${cap} for host fs read`, 'FRAME_TOO_LARGE', 'file_too_large', {
          sizeBytes: st.size,
          maxBytes: cap,
        }),
      };
    }

    const chunks: Buffer[] = [];
    let totalRead = 0;
    const readChunk = Buffer.allocUnsafe(Math.min(64 * 1024, Math.max(1, st.size || 4096)));
    while (totalRead < st.size) {
      const toRead = Math.min(readChunk.byteLength, st.size - totalRead);
      const n = fs.readSync(fd, readChunk, 0, toRead, totalRead);
      if (n <= 0) break;
      chunks.push(Buffer.from(readChunk.subarray(0, n)));
      totalRead += n;
    }
    const fullBuf = Buffer.concat(chunks, totalRead);
    const sampleLen = Math.min(fullBuf.length, 8192);
    for (let i = 0; i < sampleLen; i++) {
      if (fullBuf[i] === 0) {
        return { ok: false, error: invalidParams('binary_file_not_text', 'file contains NUL bytes (binary content is not supported by fs/read_text_file)') };
      }
    }

    let text: string;
    try {
      text = new TextDecoder('utf-8', { fatal: true }).decode(fullBuf);
    } catch {
      return { ok: false, error: invalidParams('file_not_utf8', 'file is not valid UTF-8 text') };
    }

    const rawLines = text.length === 0 ? [] : text.split(/\r?\n/);
    if (rawLines.length > 0 && rawLines[rawLines.length - 1] === '' && /(\r?\n)$/.test(text)) {
      rawLines.pop();
    }
    const startIdx = (line as number | undefined ?? 1) - 1;
    const endIdx = limit !== undefined ? Math.min(rawLines.length, startIdx + (limit as number)) : rawLines.length;
    const slice = startIdx >= rawLines.length ? [] : rawLines.slice(Math.max(0, startIdx), Math.max(0, endIdx));
    const content = slice.join('\n');
    const outBytes = Buffer.byteLength(content, 'utf8');

    if (outBytes > maxOutputBytes) {
      return {
        ok: false,
        error: makeRpcError(-32000, `selected text is ${outBytes} bytes which exceeds maxOutputBytes ${maxOutputBytes}; reduce limit`, 'FRAME_TOO_LARGE', 'output_byte_limit_exceeded', {
          returnedBytes: outBytes,
          maxOutputBytes,
        }),
      };
    }

    return {
      ok: true,
      result: { content },
      snapshot: {
        sessionId: ctx.sessionId,
        resolvedPath: check.resolvedPath,
        ...(line !== undefined ? { line: line as number } : {}),
        ...(limit !== undefined ? { limit: limit as number } : {}),
        totalLines: rawLines.length,
        returnedBytes: outBytes,
        sizeBytes: st.size,
      },
    };
  } catch (err) {
    return {
      ok: false,
      error: makeRpcError(-32000, `read failed: ${sanitizeExceptionMessage(err)}`, 'INTERNAL_ERROR', 'read_io_error'),
    };
  } finally {
    if (fd !== undefined) {
      try { fs.closeSync(fd); } catch {}
    }
  }
}

function writeAllSync(fd: number, data: Buffer): void {
  let offset = 0;
  while (offset < data.length) {
    offset += fs.writeSync(fd, data, offset, data.length - offset, offset);
  }
}

export async function writeTextFile(params: unknown, ctx: HandleFsContext): Promise<FsWriteOk | FsFail> {
  if (!isRecord(params)) return { ok: false, error: invalidParams('params_must_be_object', 'params must be an object') };
  if (params.sessionId !== undefined && params.sessionId !== ctx.sessionId) {
    return { ok: false, error: invalidParams('session_id_mismatch', 'params.sessionId does not match host session') };
  }
  if (typeof params.path !== 'string') return { ok: false, error: invalidParams('path_required', 'params.path must be a string') };
  if (typeof params.content !== 'string') return { ok: false, error: invalidParams('content_required', 'params.content must be a string') };

  const content = params.content;
  const contentBuf = Buffer.from(content, 'utf8');
  const maxWriteBytes = ctx.maxWriteBytes ?? DEFAULT_MAX_WRITE_BYTES;
  if (contentBuf.byteLength > maxWriteBytes) {
    return {
      ok: false,
      error: makeRpcError(-32000, `write payload ${contentBuf.byteLength} exceeds maxWriteBytes ${maxWriteBytes}`, 'FRAME_TOO_LARGE', 'write_payload_too_large', {
        sizeBytes: contentBuf.byteLength,
        maxWriteBytes,
      }),
    };
  }

  const ciOpt = ctx.caseInsensitive !== undefined ? { caseInsensitive: ctx.caseInsensitive } : {};
  const check = validatePathInRoots(params.path, ctx.rootSet, { mode: 'write', ...ciOpt });
  if (!check.ok) {
    return { ok: false, error: policyDenied(check.reasonCode, check.message) };
  }
  const resolvedPath = check.openPath;
  const baseCwd = ctx.baseCwd ?? sessionCwdOf(ctx.rootSet);
  const pol = await checkFsPolicy({
    mode: 'write',
    resolvedPath,
    rootSet: ctx.rootSet,
    sessionId: ctx.sessionId,
    ...(ctx.policy !== undefined ? { policy: ctx.policy } : {}),
    ...(ctx.protectedPaths !== undefined ? { protectedPaths: ctx.protectedPaths } : {}),
    ...(baseCwd !== undefined ? { baseCwd } : {}),
    ...(ctx.autonomyProfile !== undefined ? { autonomyProfile: ctx.autonomyProfile } : {}),
    ...(ctx.approveAsk !== undefined ? { approveAsk: ctx.approveAsk } : {}),
  });
  if (!pol.allowed) return { ok: false, error: policyDenied(pol.reasonCode, pol.message) };
  if (check.resolvedPath !== resolvedPath) {
    const polCanon = await checkFsPolicy({
      mode: 'write',
      resolvedPath: check.resolvedPath,
      rootSet: ctx.rootSet,
      sessionId: ctx.sessionId,
      ...(ctx.policy !== undefined ? { policy: ctx.policy } : {}),
      ...(ctx.protectedPaths !== undefined ? { protectedPaths: ctx.protectedPaths } : {}),
      ...(baseCwd !== undefined ? { baseCwd } : {}),
      ...(ctx.autonomyProfile !== undefined ? { autonomyProfile: ctx.autonomyProfile } : {}),
      ...(ctx.approveAsk !== undefined ? { approveAsk: ctx.approveAsk } : {}),
    });
    if (!polCanon.allowed) return { ok: false, error: policyDenied(polCanon.reasonCode, polCanon.message) };
  }

  // Parent directory realpath check
  const parentDir = path.dirname(resolvedPath);
  let realParent: string;
  try {
    realParent = fs.realpathSync.native(parentDir);
  } catch {
    return { ok: false, error: makeRpcError(-32000, `parent directory does not exist: ${parentDir}`, 'NOT_FOUND', 'parent_directory_not_found') };
  }
  try {
    if (!fs.statSync(realParent).isDirectory()) {
      return { ok: false, error: invalidParams('parent_not_directory', 'parent path is not a directory') };
    }
  } catch {
    return { ok: false, error: makeRpcError(-32000, 'parent directory stat failed', 'INTERNAL_ERROR', 'parent_stat_failed') };
  }

  const realWriteRoots = realRootsForMode(ctx.rootSet, 'write');
  const ci = ctx.caseInsensitive;
  if (!realWriteRoots.some((r) => isPathContainedWithin(realParent, r, ci !== undefined ? { caseInsensitive: ci } : {}))) {
    return { ok: false, error: policyDenied('parent_outside_write_roots', 'resolved parent directory is outside allowed write roots') };
  }

  // Existing target inspection + O_NOFOLLOW in-memory backup snapshot
  const maxBackupBytes = ctx.maxBackupBytes ?? DEFAULT_MAX_BACKUP_BYTES;
  let existedBefore = false;
  let previousBuf: Buffer | null = null;
  let previousContent: string | null = null;

  try {
    const lst = fs.lstatSync(resolvedPath);
    existedBefore = true;
    if (lst.isSymbolicLink()) {
      return { ok: false, error: policyDenied('symlink_write_rejected', 'refusing to write through a symlink target') };
    }
    if (!lst.isFile()) {
      return { ok: false, error: invalidParams('not_regular_file', 'existing target is not a regular file') };
    }
    if (lst.size <= maxBackupBytes) {
      const bfd = fs.openSync(resolvedPath, fs.constants.O_RDONLY | (fs.constants.O_NOFOLLOW ?? 0));
      try {
        const fst = fs.fstatSync(bfd);
        if (!fst.isFile() || fst.ino !== lst.ino || fst.dev !== lst.dev) {
          return { ok: false, error: policyDenied('file_changed_before_backup', 'file changed while preparing write backup') };
        }
        const b = Buffer.allocUnsafe(Math.max(1, fst.size));
        let off = 0;
        while (off < fst.size) {
          const n = fs.readSync(bfd, b, off, fst.size - off, off);
          if (n <= 0) break;
          off += n;
        }
        previousBuf = b.subarray(0, off);
        previousContent = previousBuf.toString('utf8');
      } finally {
        try { fs.closeSync(bfd); } catch {}
      }
    }
  } catch (err) {
    if ((err as NodeJS.ErrnoException).code !== 'ENOENT') {
      return { ok: false, error: makeRpcError(-32000, `cannot inspect existing target: ${sanitizeExceptionMessage(err)}`, 'INTERNAL_ERROR', 'target_lstat_failed') };
    }
  }

  const tmpName = `.wb-fs-${process.pid}-${randomBytes(8).toString('hex')}.tmp`;
  const tmpPath = path.join(realParent, tmpName);
  let tmpFd: number | undefined;
  let tmpCreated = false;
  let renamed = false;

  try {
    tmpFd = fs.openSync(tmpPath, fs.constants.O_WRONLY | fs.constants.O_CREAT | fs.constants.O_EXCL | (fs.constants.O_NOFOLLOW ?? 0), 0o600);
    tmpCreated = true;
    writeAllSync(tmpFd, contentBuf);
    try { fs.fsyncSync(tmpFd); } catch {}
    fs.closeSync(tmpFd);
    tmpFd = undefined;

    // Re-check target leaf before atomic rename
    if (existedBefore) {
      const curLst = fs.lstatSync(resolvedPath);
      if (curLst.isSymbolicLink()) {
        return { ok: false, error: policyDenied('symlink_swap_detected', 'target became a symlink during write — aborted') };
      }
    }

    fs.renameSync(tmpPath, resolvedPath);
    renamed = true;

    const afterStat = fs.statSync(resolvedPath);
    if (!afterStat.isFile() || afterStat.size !== contentBuf.byteLength) {
      throw new Error(`post-write verification failed (size ${afterStat.size} != ${contentBuf.byteLength})`);
    }

    let canonicalAfter = resolvedPath;
    try { canonicalAfter = fs.realpathSync.native(resolvedPath); } catch {}
    const snapshot: WriteSnapshot = {
      sessionId: ctx.sessionId,
      path: params.path,
      resolvedPath: canonicalAfter,
      existedBefore,
      oldText: previousContent,
      newText: content,
      ...(previousContent !== null ? { previousSha256: sha256Hex(previousContent) } : {}),
      newSha256: sha256Hex(content),
      sizeBytes: contentBuf.byteLength,
      diffBlock: { type: 'diff', path: resolvedPath, oldText: previousContent, newText: content },
    };

    if (ctx.onWriteSnapshot) {
      try { ctx.onWriteSnapshot(snapshot); } catch {}
    }

    return { ok: true, result: {}, snapshot };
  } catch (err) {
    if (renamed) {
      // Attempt rollback so failed verification never leaves unverified/corrupt content
      try {
        if (existedBefore && previousBuf) {
          const rollbackTmp = path.join(realParent, `.wb-fs-rb-${process.pid}-${randomBytes(6).toString('hex')}.tmp`);
          const rfd = fs.openSync(rollbackTmp, fs.constants.O_WRONLY | fs.constants.O_CREAT | fs.constants.O_EXCL, 0o600);
          try { writeAllSync(rfd, previousBuf); } finally { fs.closeSync(rfd); }
          fs.renameSync(rollbackTmp, resolvedPath);
        } else {
          fs.unlinkSync(resolvedPath);
        }
      } catch {
        // best-effort rollback
      }
    }
    const e = err as NodeJS.ErrnoException;
    if (e.code === 'EACCES' || e.code === 'EPERM') {
      return { ok: false, error: policyDenied('write_permission_denied', 'OS denied write permission for target') };
    }
    return { ok: false, error: makeRpcError(-32000, `atomic write failed: ${sanitizeExceptionMessage(err)}`, 'INTERNAL_ERROR', 'write_io_failed') };
  } finally {
    if (tmpFd !== undefined) {
      try { fs.closeSync(tmpFd); } catch {}
    }
    if (tmpCreated && !renamed) {
      try { fs.rmSync(tmpPath, { force: true }); } catch {}
    }
  }
}

export async function handleFsRequest(
  method: 'fs/read_text_file' | 'fs/write_text_file' | (string & {}),
  params: unknown,
  ctx: HandleFsContext,
): Promise<RpcReply> {
  try {
    if (method === 'fs/read_text_file') {
      const r = await readTextFile(params, ctx);
      return r.ok ? { result: r.result } : { error: r.error };
    }
    if (method === 'fs/write_text_file') {
      const w = await writeTextFile(params, ctx);
      return w.ok ? { result: w.result } : { error: w.error };
    }
    return {
      error: {
        code: -32601,
        message: `Method not found: ${String(method).slice(0, 80)}`,
        data: { domainCode: 'METHOD_NOT_FOUND', reasonCode: 'unknown_fs_method' },
      },
    };
  } catch (err) {
    return {
      error: makeRpcError(-32603, 'internal host fs handler error', 'INTERNAL_ERROR', 'unhandled_fs_error', {
        detail: sanitizeExceptionMessage(err),
      }),
    };
  }
}
