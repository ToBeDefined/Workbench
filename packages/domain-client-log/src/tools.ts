import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import zlib from 'node:zlib';
import { execFile } from 'node:child_process';
import readline from 'node:readline';
import { z } from 'zod';
import { createNativeBridge, type NativeBridge } from '@wb/native-bridge/composite';

export const DEFAULT_MAX_MATCHES = 50;
export const MAX_MATCHES_CAP = 200;
export const DEFAULT_SLICE_LINES = 200;
export const MAX_SLICE_LINES = 2000;
export const DEFAULT_SLICE_MAX_BYTES = 32 * 1024;
export const HARD_SLICE_MAX_BYTES = 64 * 1024;
export const SEARCH_MAX_LINE_SNIPPET = 400;
export const MAX_ZIP_UNCOMPRESSED_BYTES = 512 * 1024 * 1024;
export const MAX_ZIP_ENTRIES = 5000;

const FORBIDDEN_ARG_CHARS = new Set([';', '&', '|', '`', '$', '<', '>', '\\', '\n', '\r', '\0']);

export function hasShellMetaChars(s: string): boolean {
  for (const ch of s) {
    if (FORBIDDEN_ARG_CHARS.has(ch)) return true;
    if (ch.charCodeAt(0) < 32) return true;
  }
  return false;
}

const uidField = z.union([z.string().regex(/^\d{1,20}$/, 'uid must be digits only'), z.number().int().positive().max(Number.MAX_SAFE_INTEGER)])
  .transform((v) => String(v));

export const ClientLogQuerySpecSchema = z.object({
  uid: uidField.optional(),
  nnUid: uidField.optional(),
  deviceId: z.string().regex(/^[A-Za-z0-9_-]{1,64}$/, 'deviceId format invalid').optional(),
  day: z.string().regex(/^\d{8}$/, 'day must be YYYYMMDD digits').optional(),
  location: z.enum(['AUTO', 'CN', 'HK', 'US', 'SG', 'AU', 'JP']).default('CN'),
  client: z.enum(['all', 'android', 'ios', 'mac', 'moomoo_android', 'moomoo_ios', 'pc']).default('ios'),
  logType: z.enum(['all', 'crash', 'mem', 'network', 'normal', 'other', 'performance', 'sensitive']).default('normal'),
  remarks: z.string().min(1).max(120).refine((s) => !hasShellMetaChars(s), { message: 'remarks must not contain shell metacharacters' }).optional(),
  limit: z.number().int().min(1).max(20).default(3),
  localArchivePath: z.string().min(1).max(1024).refine((s) => !hasShellMetaChars(s), { message: 'localArchivePath contains forbidden characters' }).optional(),
}).strict().superRefine((val, ctx) => {
  if (!val.uid && !val.nnUid && !val.localArchivePath) {
    ctx.addIssue({ code: 'custom', message: 'either uid/nnUid (牛牛号) or localArchivePath is required', path: ['uid'] });
  }
});

const dateRangeString = z.string().regex(/^\d{4}-\d{2}-\d{2}(?:~\d{4}-\d{2}-\d{2})?$/, 'timeRange must be YYYY-MM-DD or YYYY-MM-DD~YYYY-MM-DD');

export const ClientLogFetchArgsSchema = z.object({
  querySpec: z.unknown(),
  timeRange: z.union([
    dateRangeString,
    z.object({
      start: z.string().regex(/^\d{4}-\d{2}-\d{2}$/),
      end: z.string().regex(/^\d{4}-\d{2}-\d{2}$/),
    }).strict(),
  ]).optional(),
}).strict();

export const ClientLogSearchArgsSchema = z.object({
  logArtifactId: z.string().min(1).max(1024),
  pattern: z.string().min(1).max(256),
  maxMatches: z.number().int().min(1).max(MAX_MATCHES_CAP).optional(),
}).strict();

export const ClientLogSliceArgsSchema = z.object({
  logArtifactId: z.string().min(1).max(1024),
  startLine: z.number().int().min(1).optional(),
  lineCount: z.number().int().min(1).max(MAX_SLICE_LINES).optional(),
  maxBytes: z.number().int().min(256).max(HARD_SLICE_MAX_BYTES).optional(),
}).strict();

export interface ClientLogPackConfig {
  wrapperScriptPath?: string | undefined;
  wrapperScript?: string | undefined;
  cliPath?: string | undefined;
  allowedWrapperPaths?: string[] | undefined;
  wrapperRootDir?: string | undefined;
  pythonBin?: string | undefined;
  secretRef?: string | undefined;
  credentialSecretRef?: string | undefined;
  credentialEnvVar?: string | undefined;
  domainLogsRoot?: string | undefined;
  outputRoot?: string | undefined;
  rootDir?: string | undefined;
  decryptScriptPath?: string | undefined;
  fetchTimeoutMs?: number | undefined;
  nativeDigestEnabled?: boolean | undefined;
  artifacts?: Record<string, string> | undefined;
  [key: string]: unknown;
}

export interface ClientLogExecResult {
  exitCode: number;
  stdout: string;
  stderr: string;
}

export type ClientLogExecImpl = (
  program: string,
  args: string[],
  options: { cwd: string; env: Record<string, string | undefined>; timeoutMs: number },
) => Promise<ClientLogExecResult>;

export interface LogDigesterLike {
  digestText(text: string): unknown | Promise<unknown>;
}

export interface ClientLogToolDeps {
  execFileImpl?: ClientLogExecImpl | undefined;
  digester?: LogDigesterLike | undefined;
  nowMs?: (() => number) | undefined;
}

export interface StorageLike {
  get(key: string): unknown;
  set(key: string, value: unknown): void;
  delete?(key: string): void;
}

const fallbackStore: StorageLike = new Map<string, unknown>();
const globalJobs = new Map<string, Promise<ClientLogJobInfo>>();
const globalArtifacts = new Map<string, ArtifactRecord>();

export interface ArtifactRecord {
  artifactId: string;
  filePath: string;
  root: string;
  sizeBytes: number;
  runId: string;
}

export interface ClientLogJobInfo {
  jobId: string;
  runId: string;
  status: 'running' | 'succeeded' | 'failed';
  outputDir: string;
  artifactIds: string[];
  artifacts: Array<{ artifactId: string; name: string; sizeBytes: number; filePath: string }>;
  rejectedZipEntries?: string[];
  error?: string;
  reasonCode?: string;
}

function storeGet(store: StorageLike | undefined, key: string): unknown {
  if (store && typeof store.get === 'function') {
    const v = store.get(key);
    if (v !== undefined) return v;
  }
  return fallbackStore.get(key);
}

function storeSet(store: StorageLike | undefined, key: string, value: unknown): void {
  if (store && typeof store.set === 'function') store.set(key, value);
  fallbackStore.set(key, value);
}

export function getClientLogJobSnapshot(jobId: string, store?: StorageLike): ClientLogJobInfo | undefined {
  const fromStore = storeGet(store, `client-log:job:${jobId}`);
  if (fromStore && typeof fromStore === 'object') return fromStore as ClientLogJobInfo;
  return undefined;
}

export async function waitForClientLogJob(jobId: string, timeoutMs = 15_000): Promise<ClientLogJobInfo> {
  const p = globalJobs.get(jobId);
  if (!p) {
    throw new Error(`Unknown client-log jobId: ${jobId}`);
  }
  return new Promise<ClientLogJobInfo>((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`client-log job ${jobId} did not finish within ${timeoutMs}ms`)), timeoutMs);
    p.then(
      (info) => {
        clearTimeout(timer);
        resolve(info);
      },
      (err) => {
        clearTimeout(timer);
        reject(err);
      },
    );
  });
}

export function redactLogLine(line: string): string {
  let s = String(line ?? '');
  // Phone numbers (CN mobile and long international digit sequences)
  s = s.replace(/\b1[3-9]\d{9}\b/g, '<PHONE>');
  // Mainland ID card numbers (18 chars with trailing digit/X)
  s = s.replace(/\b\d{17}[\dXx]\b/g, '<IDCARD>');
  // Explicit credential key=value or key: value patterns
  s = s.replace(/((?:token|access_?token|refresh_?token|session|cookie|password|passwd|secret|api[_-]?key|private[_-]?key)\s*[=:]\s*)("[^"]*"|'[^']*'|[^\s,;]+)/gi, '$1<redacted>');
  s = s.replace(/\bBearer\s+[A-Za-z0-9._~+/=-]{8,}/gi, 'Bearer <redacted>');
  s = s.replace(/\beyJ[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{6,}\b/g, '<JWT>');
  s = s.replace(/\b(?:glpat|ghp|gho|sk|xox[baprs])-[A-Za-z0-9_-]{8,}\b/g, '<TOKEN>');
  // Remaining long hex token blobs (40+ hex chars)
  s = s.replace(/\b[A-Fa-f0-9]{40,64}\b/g, '<HEX_TOKEN>');
  return s;
}

function isPathInside(childAbs: string, rootAbs: string): boolean {
  const rel = path.relative(rootAbs, childAbs);
  return rel === '' || (!rel.startsWith('..') && !path.isAbsolute(rel));
}

export function getDomainLogsRoot(config: ClientLogPackConfig): string {
  const configured = config.domainLogsRoot ?? config.outputRoot ?? config.rootDir;
  if (configured && typeof configured === 'string' && configured.trim() !== '') {
    return path.resolve(configured);
  }
  return path.join(os.homedir(), '.workbench', 'domain-logs');
}

export interface ZipEntryInput {
  name: string;
  data: Buffer;
}

export interface SafeZipResult {
  extractedFiles: string[];
  rejectedEntries: string[];
}

export function extractZipSafely(zipPath: string, destDir: string): SafeZipResult {
  const destAbs = path.resolve(destDir);
  fs.mkdirSync(destAbs, { recursive: true, mode: 0o700 });
  const destReal = fs.realpathSync(destAbs);
  const buf = fs.readFileSync(zipPath);
  if (buf.length > MAX_ZIP_UNCOMPRESSED_BYTES * 2) {
    const err = new Error('zip archive too large to process safely') as Error & { code?: string };
    err.code = 'ZIP_TOO_LARGE';
    throw err;
  }

  let eocdIdx = -1;
  const minScan = Math.max(0, buf.length - 65_557);
  for (let i = buf.length - 22; i >= minScan; i -= 1) {
    if (buf.readUInt32LE(i) === 0x06054b50) {
      eocdIdx = i;
      break;
    }
  }
  if (eocdIdx < 0) {
    const err = new Error(`Invalid zip archive (EOCD not found): ${zipPath}`) as Error & { code?: string };
    err.code = 'ZIP_INVALID';
    throw err;
  }

  const totalEntries = buf.readUInt16LE(eocdIdx + 10);
  const cdOffset = buf.readUInt32LE(eocdIdx + 16);
  if (totalEntries > MAX_ZIP_ENTRIES) {
    const err = new Error(`zip has too many entries (${totalEntries} > ${MAX_ZIP_ENTRIES})`) as Error & { code?: string };
    err.code = 'ZIP_TOO_MANY_ENTRIES';
    throw err;
  }

  const extractedFiles: string[] = [];
  const rejectedEntries: string[] = [];
  let offset = cdOffset;
  let uncompressedTotal = 0;

  for (let e = 0; e < totalEntries; e += 1) {
    if (offset + 46 > buf.length || buf.readUInt32LE(offset) !== 0x02014b50) {
      const err = new Error('Corrupt zip central directory header') as Error & { code?: string };
      err.code = 'ZIP_INVALID';
      throw err;
    }
    const method = buf.readUInt16LE(offset + 10);
    const compSize = buf.readUInt32LE(offset + 20);
    const uncompSize = buf.readUInt32LE(offset + 24);
    const nameLen = buf.readUInt16LE(offset + 28);
    const extraLen = buf.readUInt16LE(offset + 30);
    const commentLen = buf.readUInt16LE(offset + 32);
    const localHeaderOffset = buf.readUInt32LE(offset + 42);
    const rawName = buf.subarray(offset + 46, offset + 46 + nameLen).toString('utf8');
    offset += 46 + nameLen + extraLen + commentLen;

    const normalizedName = rawName.replace(/\\/g, '/');
    if (!isSafeZipEntryName(normalizedName)) {
      rejectedEntries.push(rawName.slice(0, 200));
      continue;
    }
    if (normalizedName.endsWith('/')) continue;

    uncompressedTotal += uncompSize;
    if (uncompSize > MAX_ZIP_UNCOMPRESSED_BYTES || uncompressedTotal > MAX_ZIP_UNCOMPRESSED_BYTES) {
      rejectedEntries.push(`${normalizedName} (size budget)`);
      continue;
    }

    const targetAbs = path.resolve(destReal, normalizedName);
    if (!isPathInside(targetAbs, destReal)) {
      rejectedEntries.push(rawName.slice(0, 200));
      continue;
    }

    if (localHeaderOffset + 30 > buf.length || buf.readUInt32LE(localHeaderOffset) !== 0x04034b50) {
      rejectedEntries.push(`${normalizedName} (bad local header)`);
      continue;
    }
    const localNameLen = buf.readUInt16LE(localHeaderOffset + 26);
    const localExtraLen = buf.readUInt16LE(localHeaderOffset + 28);
    const dataStart = localHeaderOffset + 30 + localNameLen + localExtraLen;
    if (dataStart + compSize > buf.length) {
      rejectedEntries.push(`${normalizedName} (truncated data)`);
      continue;
    }

    let content: Buffer;
    try {
      const slice = buf.subarray(dataStart, dataStart + compSize);
      if (method === 0) content = Buffer.from(slice);
      else if (method === 8) content = zlib.inflateRawSync(slice, { maxOutputLength: Math.max(uncompSize, 1) + 1024 });
      else {
        rejectedEntries.push(`${normalizedName} (unsupported compression ${method})`);
        continue;
      }
    } catch {
      rejectedEntries.push(`${normalizedName} (inflate failed)`);
      continue;
    }

    const parentDir = path.dirname(targetAbs);
    fs.mkdirSync(parentDir, { recursive: true, mode: 0o700 });
    if (fs.existsSync(targetAbs) && fs.lstatSync(targetAbs).isSymbolicLink()) {
      rejectedEntries.push(`${normalizedName} (symlink target exists)`);
      continue;
    }
    const parentReal = fs.realpathSync(parentDir);
    if (!isPathInside(parentReal, destReal)) {
      rejectedEntries.push(`${normalizedName} (realpath escapes destination)`);
      continue;
    }
    fs.writeFileSync(targetAbs, content, { mode: 0o600 });
    const fileReal = fs.realpathSync(targetAbs);
    if (isPathInside(fileReal, destReal)) {
      extractedFiles.push(fileReal);
    }
  }

  return { extractedFiles, rejectedEntries };
}

function isSafeZipEntryName(name: string): boolean {
  if (!name || name.startsWith('/') || name.startsWith('\\')) return false;
  if (/^[A-Za-z]:/.test(name)) return false;
  for (const ch of name) {
    if (ch.charCodeAt(0) < 32 || ch.charCodeAt(0) === 127) return false;
  }
  const segs = name.split('/');
  for (const s of segs) {
    if (s === '..') return false;
  }
  return true;
}

export const safeExtractZip = extractZipSafely;

function defaultExecFile(program: string, args: string[], options: { cwd: string; env: Record<string, string | undefined>; timeoutMs: number }): Promise<ClientLogExecResult> {
  return new Promise<ClientLogExecResult>((resolve) => {
    execFile(
      program,
      args,
      {
        cwd: options.cwd,
        env: options.env as NodeJS.ProcessEnv,
        timeout: options.timeoutMs,
        encoding: 'utf8',
        maxBuffer: 16 * 1024 * 1024,
        shell: false,
        windowsHide: true,
      },
      (error, stdout, stderr) => {
        const code = error ? (typeof error.code === 'number' ? error.code : 1) : 0;
        resolve({ exitCode: code, stdout: String(stdout ?? ''), stderr: String(stderr ?? '') });
      },
    );
  });
}

function isSafeProgramString(s: string): boolean {
  if (!s || s.length > 1024) return false;
  return !hasShellMetaChars(s);
}

function validateWrapperPath(config: ClientLogPackConfig, rawPath: string | undefined, label: string): { ok: true; realPath: string } | { ok: false; code: string; error: string } {
  if (!rawPath || typeof rawPath !== 'string' || rawPath.trim() === '') {
    return { ok: false, code: 'WRAPPER_NOT_CONFIGURED', error: `${label} is not configured` };
  }
  let real: string;
  try {
    real = fs.realpathSync(path.resolve(rawPath));
  } catch {
    return { ok: false, code: 'WRAPPER_INVALID', error: `${label} does not exist: ${rawPath}` };
  }
  if (!fs.statSync(real).isFile()) {
    return { ok: false, code: 'WRAPPER_INVALID', error: `${label} is not a regular file` };
  }

  const allowList = config.allowedWrapperPaths;
  if (Array.isArray(allowList) && allowList.length > 0) {
    const allowedReal = new Set<string>();
    for (const p of allowList) {
      try {
        allowedReal.add(fs.realpathSync(path.resolve(p)));
      } catch {
        // skip nonexistent allowlist entries
      }
    }
    if (!allowedReal.has(real)) {
      return { ok: false, code: 'WRAPPER_NOT_ALLOWED', error: `${label} is not in allowedWrapperPaths whitelist: ${real}` };
    }
    return { ok: true, realPath: real };
  }

  if (config.wrapperRootDir) {
    try {
      const rootReal = fs.realpathSync(path.resolve(config.wrapperRootDir));
      if (!isPathInside(real, rootReal)) {
        return { ok: false, code: 'WRAPPER_NOT_ALLOWED', error: `${label} escapes wrapperRootDir` };
      }
      return { ok: true, realPath: real };
    } catch {
      return { ok: false, code: 'WRAPPER_NOT_ALLOWED', error: `wrapperRootDir invalid` };
    }
  }

  const base = path.basename(real);
  const defaultAllowedNames = new Set(['clientlog_cli.py', 'client-log-wrapper.sh', 'client-log-wrapper.py', 'clientlog-wrapper.sh', 'decode_ftlog.py']);
  if (!defaultAllowedNames.has(base)) {
    return { ok: false, code: 'WRAPPER_NOT_ALLOWED', error: `Wrapper basename '${base}' is not in default allowed wrapper names; configure allowedWrapperPaths explicitly` };
  }
  return { ok: true, realPath: real };
}

function buildWrapperCommand(realPath: string, config: ClientLogPackConfig): { program: string; prefixArgs: string[] } | { error: string } {
  if (realPath.endsWith('.py')) {
    const py = config.pythonBin ?? 'python3';
    if (!/^[A-Za-z0-9_./-]+$/.test(py) || py.length > 128) return { error: `Invalid pythonBin config: ${py}` };
    return { program: py, prefixArgs: [realPath] };
  }
  if (!isSafeProgramString(realPath)) return { error: 'Invalid wrapper executable path' };
  return { program: realPath, prefixArgs: [] };
}

export interface CredentialResolution {
  configured: boolean;
  env?: Record<string, string>;
  error?: string | undefined;
}

export function resolveCredentialEnv(config: ClientLogPackConfig): CredentialResolution {
  const ref = config.secretRef ?? config.credentialSecretRef;
  if (!ref || typeof ref !== 'string' || ref.trim() === '') {
    return { configured: false, error: '日志平台凭证未配置（secretRef 为空）：请设置 credentialSecretRef 指向环境变量名（如 env:WB_CLIENT_LOG_TOKEN）' };
  }
  const rawRef = ref.trim();
  const envName = rawRef.startsWith('env:') ? rawRef.slice(4) : rawRef;
  if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(envName)) {
    return { configured: false, error: 'secretRef 必须是环境变量名或 env:NAME 形式（禁止把明文 token 写进配置或 prompt）' };
  }
  const token = process.env[envName];
  if (!token || token.length === 0) {
    return { configured: false, error: `凭证环境变量 ${envName} 未设置或为空；请在本机环境中配置后再拉取日志` };
  }
  const targetEnvVar = config.credentialEnvVar && /^[A-Za-z_][A-Za-z0-9_]*$/.test(config.credentialEnvVar) ? config.credentialEnvVar : 'CLIENTLOG_TOKEN';
  return {
    configured: true,
    env: { [targetEnvVar]: token, [envName]: token },
  };
}

function dayFromTimeRange(timeRange: unknown): string | undefined {
  if (typeof timeRange === 'string') {
    const first = timeRange.slice(0, 10).replace(/-/g, '');
    return /^\d{8}$/.test(first) ? first : undefined;
  }
  if (timeRange && typeof timeRange === 'object' && typeof (timeRange as { start?: unknown }).start === 'string') {
    const d = (timeRange as { start: string }).start.replace(/-/g, '');
    return /^\d{8}$/.test(d) ? d : undefined;
  }
  return undefined;
}

function walkFilesSync(dir: string, maxCount = 2000): string[] {
  const out: string[] = [];
  if (!fs.existsSync(dir)) return out;
  const stack = [dir];
  while (stack.length > 0 && out.length < maxCount) {
    const cur = stack.pop()!;
    let entries: fs.Dirent[] = [];
    try {
      entries = fs.readdirSync(cur, { withFileTypes: true });
    } catch {
      continue;
    }
    for (const e of entries) {
      const full = path.join(cur, e.name);
      if (e.isDirectory()) stack.push(full);
      else if (e.isFile()) out.push(full);
    }
  }
  return out;
}

function registerArtifact(store: StorageLike | undefined, rec: ArtifactRecord): void {
  globalArtifacts.set(rec.artifactId, rec);
  storeSet(store, `client-log:artifact:${rec.artifactId}`, rec);
}

async function executeFetchJob(
  jobId: string,
  runId: string,
  rootReal: string,
  runDir: string,
  cfg: ClientLogPackConfig,
  query: z.infer<typeof ClientLogQuerySpecSchema>,
  day: string | undefined,
  uid: string | undefined,
  credEnv: Record<string, string>,
  deps: ClientLogToolDeps,
  store?: StorageLike,
): Promise<ClientLogJobInfo> {
  const rawDir = path.join(runDir, 'raw');
  const decodedDir = path.join(runDir, 'decoded');
  fs.mkdirSync(rawDir, { recursive: true, mode: 0o700 });
  fs.mkdirSync(decodedDir, { recursive: true, mode: 0o700 });

  const info: ClientLogJobInfo = {
    jobId,
    runId,
    status: 'running',
    outputDir: runDir,
    artifactIds: [],
    artifacts: [],
  };
  storeSet(store, `client-log:job:${jobId}`, { ...info });

  const rejectedZip: string[] = [];
  try {
    const execImpl = deps.execFileImpl ?? defaultExecFile;
    const timeoutMs = cfg.fetchTimeoutMs ?? 10 * 60_000;
    const baseEnv = { ...process.env, ...credEnv };
    const archivePaths: string[] = [];

    if (query.localArchivePath) {
      const absLocal = path.resolve(query.localArchivePath);
      if (!fs.existsSync(absLocal)) {
        throw new Error(`localArchivePath does not exist: ${absLocal}`);
      }
      const realLocal = fs.realpathSync(absLocal);
      archivePaths.push(realLocal);
    } else {
      const wrapperReal = validateWrapperPath(cfg, cfg.wrapperScriptPath ?? cfg.wrapperScript ?? cfg.cliPath, 'wrapperScriptPath');
      if (!wrapperReal.ok) throw new Error(`${wrapperReal.code}: ${wrapperReal.error}`);
      const cmd = buildWrapperCommand(wrapperReal.realPath, cfg);
      if ('error' in cmd) throw new Error(cmd.error);

      const args = [
        ...cmd.prefixArgs,
        'fetch',
        '--uid', String(uid),
        '--day', String(day),
        '--location', query.location,
        '--client', query.client,
        '--log-type', query.logType,
        '--out', rawDir,
        '--limit', String(query.limit),
      ];
      if (query.deviceId) args.push('--device-id', query.deviceId);
      if (query.remarks) args.push('--remarks', query.remarks);

      const res = await execImpl(cmd.program, args, { cwd: runDir, env: baseEnv, timeoutMs });
      if (res.exitCode !== 0) {
        throw new Error(`wrapper fetch exited ${res.exitCode}: ${redactLogLine(res.stderr.slice(-600))}`);
      }
      const produced = walkFilesSync(rawDir);
      archivePaths.push(...produced);
    }

    const extractZips = (paths: string[]): void => {
      for (const p of paths) {
        if (p.toLowerCase().endsWith('.zip')) {
          const sub = path.join(decodedDir, path.basename(p).replace(/\.zip$/i, '').replace(/[^A-Za-z0-9_.-]/g, '_'));
          const zres = extractZipSafely(p, sub);
          rejectedZip.push(...zres.rejectedEntries);
          for (const f of zres.extractedFiles) archivePaths.push(f);
        }
      }
    };
    extractZips([...archivePaths]);

    // Decrypt .ftlog files if decryptScriptPath configured
    const ftlogs = archivePaths.filter((p) => p.toLowerCase().endsWith('.ftlog'));
    if (ftlogs.length > 0 && cfg.decryptScriptPath) {
      const decWrap = validateWrapperPath({ ...cfg, allowedWrapperPaths: cfg.allowedWrapperPaths }, cfg.decryptScriptPath, 'decryptScriptPath');
      if (decWrap.ok) {
        const cmd = buildWrapperCommand(decWrap.realPath, cfg);
        if (!('error' in cmd)) {
          for (const ft of ftlogs) {
            await execImpl(cmd.program, [...cmd.prefixArgs, ft, decodedDir], { cwd: runDir, env: baseEnv, timeoutMs });
          }
        }
      }
    }

    // Re-collect log files strictly under controlled root
    const candidates = [...new Set(walkFilesSync(runDir))];
    const logFiles = candidates.filter((p) => {
      const lower = p.toLowerCase();
      if (!lower.endsWith('.log') && !lower.endsWith('.txt') && !lower.endsWith('.logcat')) return false;
      if (lower.includes(`${path.sep}raw${path.sep}`) && fs.existsSync(p) && lower.endsWith('.zip')) return false;
      const real = fs.realpathSync(p);
      return isPathInside(real, rootReal);
    });

    for (const file of logFiles) {
      const realFile = fs.realpathSync(file);
      if (!isPathInside(realFile, rootReal)) continue;
      const artifactId = `log_${crypto.createHash('sha256').update(realFile).digest('hex').slice(0, 20)}`;
      const sizeBytes = fs.statSync(realFile).size;
      const rec: ArtifactRecord = { artifactId, filePath: realFile, root: rootReal, sizeBytes, runId };
      registerArtifact(store, rec);
      if (!info.artifactIds.includes(artifactId)) {
        info.artifactIds.push(artifactId);
        info.artifacts.push({ artifactId, name: path.basename(realFile), sizeBytes, filePath: realFile });
      }
    }

    info.status = 'succeeded';
    if (rejectedZip.length > 0) info.rejectedZipEntries = rejectedZip;
    storeSet(store, `client-log:job:${jobId}`, info);
    return info;
  } catch (err) {
    info.status = 'failed';
    info.error = redactLogLine(err instanceof Error ? err.message : String(err)).slice(0, 1000);
    if (info.error.includes('ZIP_')) info.reasonCode = 'ZIP_ERROR';
    storeSet(store, `client-log:job:${jobId}`, info);
    return info;
  }
}

export async function runClientLogFetch(
  config: ClientLogPackConfig,
  rawArgs: unknown,
  deps: ClientLogToolDeps = {},
  store?: StorageLike,
): Promise<Record<string, unknown>> {
  const outer = ClientLogFetchArgsSchema.safeParse(rawArgs);
  if (!outer.success) {
    return { ok: false, code: 'INVALID_ARGUMENTS', error: outer.error.issues.map((i) => `${i.path.join('.')}: ${i.message}`).join('; '), message: 'client_log_fetch 参数校验失败（禁止任意 shell/额外字段）' };
  }
  const inner = ClientLogQuerySpecSchema.safeParse(outer.data.querySpec);
  if (!inner.success) {
    return {
      ok: false,
      code: 'INVALID_ARGUMENTS',
      error: inner.error.issues.map((i) => `${i.path.join('.')}: ${i.message}`).join('; '),
      message: 'client_log_fetch querySpec 参数格式校验失败，未执行任何外部命令',
    };
  }
  const q = inner.data;
  const uid = q.uid ?? q.nnUid;
  const day = q.day ?? dayFromTimeRange(outer.data.timeRange);

  if (!q.localArchivePath && !day) {
    return { ok: false, code: 'INVALID_ARGUMENTS', error: 'day (YYYYMMDD) or timeRange is required for platform log fetch' };
  }

  const cred = q.localArchivePath ? { configured: true, env: {} as Record<string, string> } : resolveCredentialEnv(config);
  if (!cred.configured) {
    return {
      ok: false,
      code: 'CREDENTIAL_NOT_CONFIGURED',
      configured: false,
      status: 'not_started',
      error: cred.error ?? '日志平台凭证未配置',
    };
  }

  if (!q.localArchivePath) {
    const wrapCheck = validateWrapperPath(config, config.wrapperScriptPath ?? config.wrapperScript ?? config.cliPath, 'wrapperScriptPath');
    if (!wrapCheck.ok) {
      return { ok: false, code: wrapCheck.code, error: wrapCheck.error, status: 'not_started' };
    }
  }

  const rootAbs = getDomainLogsRoot(config);
  fs.mkdirSync(rootAbs, { recursive: true, mode: 0o700 });
  const rootReal = fs.realpathSync(rootAbs);
  const runId = crypto.randomUUID();
  const jobId = crypto.randomUUID();
  const runDir = path.join(rootReal, runId);
  if (path.dirname(runDir) !== rootReal || !isPathInside(runDir, rootReal)) {
    return { ok: false, code: 'OUTPUT_PATH_INVALID', error: 'run output path escapes controlled root' };
  }
  fs.mkdirSync(runDir, { recursive: true, mode: 0o700 });
  const runReal = fs.realpathSync(runDir);
  if (!isPathInside(runReal, rootReal)) {
    return { ok: false, code: 'OUTPUT_PATH_INVALID', error: 'run output realpath escapes controlled root' };
  }

  const jobPromise = executeFetchJob(jobId, runId, rootReal, runReal, config, q, day, uid, cred.env ?? {}, deps, store);
  globalJobs.set(jobId, jobPromise);
  void jobPromise.finally(() => {
    // Keep completed snapshot available via globalJobs resolved promise; bound map size to last 500 jobs.
    if (globalJobs.size > 500) {
      const firstKey = globalJobs.keys().next().value as string | undefined;
      if (firstKey !== undefined) globalJobs.delete(firstKey);
    }
  });

  return { jobId, status: 'started' };
}

function resolveArtifactFile(logArtifactId: string, config: ClientLogPackConfig, store?: StorageLike): { ok: true; filePath: string } | { ok: false; code: string; error: string } {
  if (!logArtifactId || logArtifactId.includes('\0')) {
    return { ok: false, code: 'LOG_ARTIFACT_INVALID', error: 'invalid logArtifactId' };
  }
  const rootAbs = getDomainLogsRoot(config);

  const lookupStored = (rec: unknown): { ok: true; filePath: string } | { ok: false; code: string; error: string } | null => {
    if (rec && typeof rec === 'object') {
      const r = rec as Partial<ArtifactRecord>;
      if (typeof r.filePath === 'string' && fs.existsSync(r.filePath)) {
        const realFile = fs.realpathSync(r.filePath);
        const rootReal = fs.realpathSync(r.root ?? rootAbs);
        if (isPathInside(realFile, rootReal)) return { ok: true, filePath: realFile };
        return { ok: false, code: 'ARTIFACT_OUTSIDE_ROOT', error: 'artifact file realpath escapes controlled log root' };
      }
    }
    return null;
  };

  const stored = lookupStored(storeGet(store, `client-log:artifact:${logArtifactId}`)) ?? lookupStored(globalArtifacts.get(logArtifactId));
  if (stored !== null) return stored;

  const rawStored = storeGet(store, `client-log:artifact:${logArtifactId}`) ?? globalArtifacts.get(logArtifactId);
  if (rawStored && typeof rawStored === 'object') {
    const r = rawStored as Partial<ArtifactRecord>;
    if (typeof r.filePath === 'string') {
      if (!fs.existsSync(r.filePath)) return { ok: false, code: 'LOG_ARTIFACT_NOT_FOUND', error: `artifact file no longer exists: ${path.basename(r.filePath)}` };
      return { ok: false, code: 'ARTIFACT_OUTSIDE_ROOT', error: 'artifact file escapes controlled root' };
    }
  }

  if (config.artifacts && typeof config.artifacts[logArtifactId] === 'string') {
    const p = path.resolve(config.artifacts[logArtifactId]);
    if (fs.existsSync(p)) {
      const rootReal = fs.realpathSync(rootAbs);
      const realFile = fs.realpathSync(p);
      if (isPathInside(realFile, rootReal)) return { ok: true, filePath: realFile };
      return { ok: false, code: 'ARTIFACT_OUTSIDE_ROOT', error: 'artifact outside controlled root' };
    }
  }

  if (fs.existsSync(rootAbs)) {
    const rootReal = fs.realpathSync(rootAbs);
    const candidate = path.resolve(rootReal, logArtifactId);
    if (isPathInside(candidate, rootReal) && fs.existsSync(candidate) && fs.statSync(candidate).isFile()) {
      const realFile = fs.realpathSync(candidate);
      if (isPathInside(realFile, rootReal)) return { ok: true, filePath: realFile };
    }
  }

  if (fs.existsSync(logArtifactId) && fs.statSync(logArtifactId).isFile()) {
    const realOutside = fs.realpathSync(logArtifactId);
    const rootReal = fs.existsSync(rootAbs) ? fs.realpathSync(rootAbs) : rootAbs;
    if (!isPathInside(realOutside, rootReal)) {
      return { ok: false, code: 'ARTIFACT_OUTSIDE_ROOT', error: 'logArtifactId resolves to a file outside controlled log root' };
    }
  }

  return { ok: false, code: 'LOG_ARTIFACT_NOT_FOUND', error: `logArtifactId not found or not inside controlled log root: ${logArtifactId}` };
}

let sharedBridge: NativeBridge | undefined;
function getBridge(): NativeBridge {
  if (!sharedBridge) sharedBridge = createNativeBridge();
  return sharedBridge;
}

export async function closeClientLogDigester(): Promise<void> {
  if (sharedBridge) {
    const b = sharedBridge;
    sharedBridge = undefined;
    await b.close().catch(() => undefined);
  }
}

async function buildDigestSummary(text: string, config: ClientLogPackConfig, deps: ClientLogToolDeps): Promise<Record<string, unknown> | undefined> {
  try {
    let raw: unknown;
    if (deps.digester) {
      raw = await deps.digester.digestText(text);
    } else if (config.nativeDigestEnabled !== false) {
      raw = await getBridge().digestText(text);
    } else {
      return undefined;
    }
    if (raw && typeof raw === 'object') {
      const r = raw as Record<string, unknown>;
      return {
        summary: typeof r.summary === 'string' ? redactLogLine(r.summary) : '',
        errorCount: typeof r.errorCount === 'number' ? r.errorCount : (Array.isArray(r.diagnostics) ? r.diagnostics.length : 0),
        engine: typeof r._engine === 'string' ? r._engine : undefined,
      };
    }
  } catch {
    return undefined;
  }
  return undefined;
}

export async function runClientLogSearch(
  config: ClientLogPackConfig,
  rawArgs: unknown,
  deps: ClientLogToolDeps = {},
  store?: StorageLike,
): Promise<Record<string, unknown>> {
  const parsed = ClientLogSearchArgsSchema.safeParse(rawArgs);
  if (!parsed.success) {
    return { ok: false, code: 'INVALID_ARGUMENTS', error: parsed.error.issues.map((i) => `${i.path.join('.')}: ${i.message}`).join('; ') };
  }
  const resolved = resolveArtifactFile(parsed.data.logArtifactId, config, store);
  if (!resolved.ok) return { ok: false, code: resolved.code, error: resolved.error };

  const maxMatches = parsed.data.maxMatches ?? DEFAULT_MAX_MATCHES;
  let regex: RegExp | null = null;
  try {
    regex = new RegExp(parsed.data.pattern, 'i');
  } catch {
    const escaped = parsed.data.pattern.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
    regex = new RegExp(escaped, 'i');
  }

  const stream = fs.createReadStream(resolved.filePath, { encoding: 'utf8' });
  const rl = readline.createInterface({ input: stream, crlfDelay: Infinity });
  const matches: Array<{ line: number; text: string }> = [];
  const snippetChunks: string[] = [];
  let lineNo = 0;
  let truncated = false;

  try {
    for await (const line of rl) {
      lineNo += 1;
      const text = String(line);
      if (regex.test(text)) {
        const clean = redactLogLine(text).slice(0, SEARCH_MAX_LINE_SNIPPET);
        matches.push({ line: lineNo, text: clean });
        if (snippetChunks.join('\n').length < 32 * 1024) snippetChunks.push(clean);
        if (matches.length >= maxMatches) {
          truncated = true;
          rl.close();
          stream.destroy();
          break;
        }
      }
      if (lineNo >= 500_000) {
        truncated = true;
        rl.close();
        stream.destroy();
        break;
      }
    }
  } finally {
    rl.close();
    stream.destroy();
  }

  const digest = await buildDigestSummary(snippetChunks.join('\n'), config, deps);
  const matchedLines = matches.map((m) => m.text);
  return {
    ok: true,
    logArtifactId: parsed.data.logArtifactId,
    pattern: parsed.data.pattern,
    matchCount: matches.length,
    maxMatches,
    truncated,
    totalLinesScanned: lineNo,
    matches,
    matchedLines,
    ...(digest !== undefined ? { digest } : {}),
  };
}

export async function runClientLogSlice(
  config: ClientLogPackConfig,
  rawArgs: unknown,
  _deps: ClientLogToolDeps = {},
  store?: StorageLike,
): Promise<Record<string, unknown>> {
  const parsed = ClientLogSliceArgsSchema.safeParse(rawArgs);
  if (!parsed.success) {
    return { ok: false, code: 'INVALID_ARGUMENTS', error: parsed.error.issues.map((i) => `${i.path.join('.')}: ${i.message}`).join('; ') };
  }
  const resolved = resolveArtifactFile(parsed.data.logArtifactId, config, store);
  if (!resolved.ok) return { ok: false, code: resolved.code, error: resolved.error };

  const startLine = parsed.data.startLine ?? 1;
  const lineCount = parsed.data.lineCount ?? DEFAULT_SLICE_LINES;
  const maxBytes = Math.min(parsed.data.maxBytes ?? DEFAULT_SLICE_MAX_BYTES, HARD_SLICE_MAX_BYTES);

  const stream = fs.createReadStream(resolved.filePath, { encoding: 'utf8' });
  const rl = readline.createInterface({ input: stream, crlfDelay: Infinity });
  const lines: string[] = [];
  const entries: Array<{ line: number; text: string }> = [];
  let lineNo = 0;
  let bytes = 0;
  let truncatedByBytes = false;
  let hasMore = false;

  try {
    for await (const line of rl) {
      lineNo += 1;
      if (lineNo < startLine) continue;
      if (lines.length >= lineCount) {
        hasMore = true;
        rl.close();
        stream.destroy();
        break;
      }
      const clean = redactLogLine(String(line)).slice(0, 2048);
      const b = Buffer.byteLength(clean, 'utf8') + 1;
      if (bytes + b > maxBytes && lines.length > 0) {
        truncatedByBytes = true;
        hasMore = true;
        rl.close();
        stream.destroy();
        break;
      }
      lines.push(clean);
      entries.push({ line: lineNo, text: clean });
      bytes += b;
    }
  } finally {
    rl.close();
    stream.destroy();
  }

  return {
    ok: true,
    logArtifactId: parsed.data.logArtifactId,
    startLine,
    endLine: lines.length > 0 ? startLine + lines.length - 1 : startLine - 1,
    lineCount: lines.length,
    requestedLineCount: lineCount,
    lines,
    entries,
    text: lines.join('\n'),
    bytesReturned: bytes,
    maxBytes,
    truncatedByBytes,
    truncated: truncatedByBytes || hasMore,
    hasMore,
    nextStartLine: hasMore ? startLine + lines.length : null,
  };
}

export const clientLogFetchToolSpec = {
  name: 'client_log_fetch',
  description: 'Start an asynchronous, approval-gated client log fetch/decrypt job via a whitelisted wrapper script (structured params only, credentials from secretRef env, never raw shell strings). Returns {jobId, status:"started"}.',
  inputSchema: {
    type: 'object',
    properties: {
      querySpec: { type: 'object' },
      timeRange: { oneOf: [{ type: 'string' }, { type: 'object' }] },
    },
    required: ['querySpec'],
    additionalProperties: false,
  },
  riskClass: 'medium',
} as const;

export const clientLogSearchToolSpec = {
  name: 'client_log_search',
  description: 'Search a fetched/decrypted local log artifact by regex/keyword on Runner host and return redacted matching line snippets (maxMatches capped, secrets/phone/ID-card masked).',
  inputSchema: {
    type: 'object',
    properties: { logArtifactId: { type: 'string' }, pattern: { type: 'string' }, maxMatches: { type: 'number' } },
    required: ['logArtifactId', 'pattern'],
    additionalProperties: false,
  },
  riskClass: 'low',
} as const;

export const clientLogSliceToolSpec = {
  name: 'client_log_slice',
  description: 'Read a bounded line window of a local log artifact with byte cap and automatic masking of tokens, phone numbers and ID-card-like strings.',
  inputSchema: {
    type: 'object',
    properties: { logArtifactId: { type: 'string' }, startLine: { type: 'number' }, lineCount: { type: 'number' }, maxBytes: { type: 'number' } },
    required: ['logArtifactId'],
    additionalProperties: false,
  },
  riskClass: 'low',
} as const;
