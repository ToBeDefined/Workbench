import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import type { ContextStore } from './store.js';
import type { Provenance } from './blocks.js';

export const FORBIDDEN_INTERACTIVE_IMPORT_FLAGS = Object.freeze(['--from-codex', '--from-agy', '--from-claude']);

export function assertNoInteractiveImportFlags(argv: readonly string[]): void {
  for (const a of argv) {
    if (FORBIDDEN_INTERACTIVE_IMPORT_FLAGS.includes(a)) {
      throw new ForeignImportError(`Interactive picker flag '${a}' is forbidden in headless import`, {
        code: 'INVALID_INPUT',
        reasonCode: 'interactive_import_flag_forbidden',
      });
    }
  }
}

export class ForeignImportError extends Error {
  readonly code: string;
  readonly reasonCode: string;
  readonly details?: Record<string, unknown>;
  constructor(message: string, opts: { code?: string; reasonCode?: string; details?: Record<string, unknown> } = {}) {
    super(message);
    this.name = 'ForeignImportError';
    this.code = opts.code ?? 'INFRA_ERROR';
    this.reasonCode = opts.reasonCode ?? 'foreign_import_failed';
    if (opts.details !== undefined) this.details = opts.details;
  }
}

export interface ImportClaudeToOmpInput {
  sourceJsonlPath: string;
  targetCwd: string;
  /** Session/agent storage isolation directory (used for child env PI_CODING_AGENT_DIR, NOT a CLI flag). */
  sessionDir?: string;
  /** Optional explicit agent profile dir overriding PI_CODING_AGENT_DIR for import child. */
  profileDir?: string;
  ompBinaryPath?: string;
  timeoutMs?: number;
  env?: Record<string, string>;
  contextStore?: ContextStore;
  threadId?: string;
  targetBindingId?: string;
  sourceSessionId?: string;
  provenanceAuthorKind?: Provenance['authorKind'];
}

export interface ImportClaudeToOmpResult {
  ok: true;
  strategy: 'foreign_import_to_omp';
  program: string;
  args: string[];
  sessionFilePath: string;
  sessionPath: string;
  sourceSessionId?: string;
  sourceHeaderType?: string;
  sourceTitle?: string;
  sourceSha256Before: string;
  sourceSha256After: string;
  sourceUnchanged: true;
  provenanceRecorded: boolean;
  provenanceBlockVersion?: number;
  durationMs: number;
}

function sha256FileStream(filePath: string): Promise<string> {
  return new Promise<string>((resolve, reject) => {
    const hash = createHash('sha256');
    const rs = fs.createReadStream(filePath);
    rs.on('data', (chunk) => hash.update(chunk));
    rs.on('end', () => resolve(hash.digest('hex')));
    rs.on('error', reject);
  });
}

export function findExecutableOnPath(command: string): string | null {
  if (!command) return null;
  if (command.includes(path.sep)) {
    const abs = path.resolve(command);
    return fs.existsSync(abs) ? abs : null;
  }
  for (const dir of (process.env.PATH ?? '').split(path.delimiter)) {
    if (!dir) continue;
    const cand = path.join(dir, command);
    try { fs.accessSync(cand, fs.constants.X_OK); return cand; } catch {}
  }
  return null;
}

export function resolveDefaultOmpBinary(): string {
  if (process.env.WB_OMP_BIN && fs.existsSync(process.env.WB_OMP_BIN)) return process.env.WB_OMP_BIN;
  const p = findExecutableOnPath('omp');
  if (p) return p;
  const tern = path.join(os.homedir(), 'Library/Application Support/Tern/omp/bin/omp');
  if (fs.existsSync(tern)) return tern;
  throw new ForeignImportError('omp binary not found on PATH (pass ompBinaryPath explicitly)', { code: 'INFRA_ERROR', reasonCode: 'omp_binary_not_found' });
}

export interface ClaudeJsonlPrecheck {
  headerType: string;
  title?: string;
  sessionId?: string;
}

export function precheckClaudeJsonl(sourceJsonlPath: string, targetCwd: string): ClaudeJsonlPrecheck {
  if (!sourceJsonlPath || !fs.existsSync(sourceJsonlPath)) {
    throw new ForeignImportError(`source JSONL does not exist: ${sourceJsonlPath}`, { code: 'NOT_FOUND', reasonCode: 'source_jsonl_not_found' });
  }
  const st = fs.statSync(sourceJsonlPath);
  if (!st.isFile()) {
    throw new ForeignImportError(`source path is not a regular file: ${sourceJsonlPath}`, { code: 'INVALID_INPUT', reasonCode: 'source_not_regular_file' });
  }
  if (!targetCwd || !fs.existsSync(targetCwd) || !fs.statSync(targetCwd).isDirectory()) {
    throw new ForeignImportError(`targetCwd is not an existing directory: ${targetCwd}`, { code: 'INVALID_INPUT', reasonCode: 'target_cwd_not_found' });
  }

  // Bounded first-64KiB read (never loads whole transcript into memory)
  const fd = fs.openSync(sourceJsonlPath, 'r');
  let firstLine = '';
  try {
    const buf = Buffer.alloc(64 * 1024);
    const n = fs.readSync(fd, buf, 0, buf.length, 0);
    const text = buf.subarray(0, n).toString('utf8');
    firstLine = text;
  } finally {
    fs.closeSync(fd);
  }

  const nonEmptyLines = firstLine.split('\n').map((l) => l.trim()).filter(Boolean).slice(0, 32);
  if (nonEmptyLines.length === 0) {
    throw new ForeignImportError('source JSONL is empty or first line blank', { code: 'INVALID_INPUT', reasonCode: 'source_jsonl_empty' });
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(nonEmptyLines[0]!);
  } catch {
    throw new ForeignImportError('source JSONL first line is not valid JSON', { code: 'INVALID_INPUT', reasonCode: 'source_first_line_invalid_json' });
  }
  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
    throw new ForeignImportError('source JSONL first line must be a JSON header object', { code: 'INVALID_INPUT', reasonCode: 'source_first_line_not_object' });
  }
  const obj = parsed as Record<string, unknown>;
  const headerType = typeof obj.type === 'string' ? obj.type : 'unknown';
  const title = typeof obj.title === 'string' ? obj.title : (typeof obj.summary === 'string' ? obj.summary : undefined);
  let sid = typeof obj.sessionId === 'string' ? obj.sessionId : undefined;
  if (!sid) {
    for (const l of nonEmptyLines.slice(1)) {
      try {
        const row = JSON.parse(l) as Record<string, unknown>;
        if (row && typeof row.sessionId === 'string') { sid = row.sessionId; break; }
      } catch { break; }
    }
  }
  return {
    headerType,
    ...(title !== undefined ? { title } : {}),
    ...(sid !== undefined ? { sessionId: sid } : {}),
  };
}

export function parseImportedSessionPathFromStdout(stdout: string): string | undefined {
  const lines = stdout.split(/\r?\n/).map((l) => l.trim()).filter(Boolean);
  // 1) Explicit JSON object line {sessionFile|sessionPath|path: "..."}
  for (let i = lines.length - 1; i >= 0; i--) {
    const line = lines[i]!;
    if (line.startsWith('{')) {
      try {
        const o = JSON.parse(line) as Record<string, unknown>;
        const p = o.sessionFile ?? o.sessionPath ?? o.path;
        if (typeof p === 'string' && p.length > 0) return p;
      } catch {}
    }
  }
  // 2) Last line that is an existing file path or ends with .jsonl
  for (let i = lines.length - 1; i >= 0; i--) {
    const line = lines[i]!;
    if (fs.existsSync(line) && fs.statSync(line).isFile()) return line;
    const m = /(\/[^\s"']+\.jsonl)\b/.exec(line);
    if (m && m[1]) return m[1];
    if (line.endsWith('.jsonl')) return line;
  }
  return undefined;
}

function redactTail(s: string): string {
  return s.replace(/sk-[A-Za-z0-9_-]{6,}/g, '<redacted>').slice(-4_000);
}

export async function importClaudeToOmp(input: ImportClaudeToOmpInput): Promise<ImportClaudeToOmpResult> {
  const pre = precheckClaudeJsonl(input.sourceJsonlPath, input.targetCwd);
  const sourceAbs = path.resolve(input.sourceJsonlPath);
  const targetAbs = path.resolve(input.targetCwd);
  const sourceSha256Before = await sha256FileStream(sourceAbs);
  const sourceStatBefore = fs.statSync(sourceAbs);

  const program = input.ompBinaryPath ?? resolveDefaultOmpBinary();
  // Exact official non-interactive argv: omp session import-claude <path> --cwd <dir>
  const args = ['session', 'import-claude', sourceAbs, '--cwd', targetAbs];
  assertNoInteractiveImportFlags([program, ...args]);

  const env: Record<string, string> = {
    PATH: process.env.PATH ?? '/usr/bin:/bin',
    HOME: process.env.HOME ?? '/tmp',
    LANG: 'en_US.UTF-8',
    LC_ALL: 'en_US.UTF-8',
    ...input.env,
  };
  const isolationDir = input.profileDir ?? (input.sessionDir ? (path.basename(input.sessionDir) === 'sessions' ? path.dirname(input.sessionDir) : input.sessionDir) : undefined);
  if (isolationDir) {
    env.PI_CODING_AGENT_DIR = isolationDir;
    env.OMP_AGENT_DIR = isolationDir;
  }

  const timeoutMs = input.timeoutMs ?? 60_000;
  const startedAt = Date.now();

  const { exitCode, signal, stdout, stderr } = await new Promise<{ exitCode: number | null; signal: NodeJS.Signals | null; stdout: string; stderr: string }>((resolve, reject) => {
    const child = spawn(program, args, {
      cwd: targetAbs,
      env,
      shell: false,
      detached: process.platform !== 'win32',
      stdio: ['ignore', 'pipe', 'pipe'],
      windowsHide: true,
    });

    let out = '';
    let errBuf = '';
    let settled = false;

    const finish = (val: { exitCode: number | null; signal: NodeJS.Signals | null; stdout: string; stderr: string } | null, err?: Error) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      if (err) reject(err);
      else if (val) resolve(val);
    };

    const timer = setTimeout(() => {
      try { if (child.pid) process.kill(-child.pid, 'SIGKILL'); } catch {}
      try { child.kill('SIGKILL'); } catch {}
      finish(null, new ForeignImportError(`omp import-claude timed out after ${timeoutMs}ms and process group was killed`, {
        code: 'TIMEOUT',
        reasonCode: 'import_claude_timeout',
      }));
    }, timeoutMs);
    timer.unref?.();

    child.stdout?.on('data', (d: Buffer) => { out = (out + d.toString('utf8')).slice(0, 2_000_000); });
    child.stderr?.on('data', (d: Buffer) => { errBuf = (errBuf + d.toString('utf8')).slice(-32_768); });
    child.on('error', (e) => {
      finish(null, new ForeignImportError(`failed to spawn omp for import-claude: ${e.message}`, { code: 'INFRA_ERROR', reasonCode: 'omp_spawn_failed' }));
    });
    child.on('close', (code, sig) => {
      finish({ exitCode: code, signal: sig, stdout: out, stderr: errBuf });
    });
  });

  const sourceSha256After = await sha256FileStream(sourceAbs);
  const sourceStatAfter = fs.statSync(sourceAbs);
  if (sourceSha256Before !== sourceSha256After || sourceStatBefore.size !== sourceStatAfter.size) {
    throw new ForeignImportError('source Claude JSONL was modified during import (integrity violation)', {
      code: 'INTERNAL_ERROR',
      reasonCode: 'source_file_modified_during_import',
    });
  }

  if (exitCode !== 0) {
    throw new ForeignImportError(`omp session import-claude exited with code=${exitCode} signal=${signal ?? 'none'}: ${redactTail(stderr) || redactTail(stdout)}`, {
      code: 'INFRA_ERROR',
      reasonCode: 'import_claude_nonzero_exit',
      details: { exitCode },
    });
  }

  const parsedPath = parseImportedSessionPathFromStdout(stdout);
  if (!parsedPath || !fs.existsSync(parsedPath) || !fs.statSync(parsedPath).isFile()) {
    throw new ForeignImportError(`omp import-claude stdout did not yield an existing session .jsonl file (parsed=${String(parsedPath)}): ${redactTail(stdout)}`, {
      code: 'INFRA_ERROR',
      reasonCode: 'import_output_missing_session_file',
    });
  }

  const sessionFilePath = path.resolve(parsedPath);
  const sessionIdFromFile = /_([0-9a-f-]{36})\.jsonl$/.exec(path.basename(sessionFilePath))?.[1];
  const sourceSessionId = input.sourceSessionId ?? pre.sessionId ?? sessionIdFromFile;

  let provenanceRecorded = false;
  let provenanceBlockVersion: number | undefined;
  if (input.contextStore && input.threadId) {
    const put = input.contextStore.putBlock({
      threadId: input.threadId,
      kind: 'foreign_session_import',
      content: {
        sourceHarness: 'claude',
        ...(sourceSessionId !== undefined ? { sourceSessionId } : {}),
        sourceJsonlPath: sourceAbs,
        targetSessionFile: sessionFilePath,
        ...(input.targetBindingId !== undefined ? { targetBindingId: input.targetBindingId } : {}),
        targetCwd: targetAbs,
        importedAt: Date.now(),
        signedThinkingNote: '跨 provider 导入时签名 thinking (thinkingSignature/encrypted_thinking) 不应直接续用，仅复用语义消息与工具结果。',
      },
      provenance: {
        authorKind: input.provenanceAuthorKind ?? 'workbench_policy',
        threadId: input.threadId,
        ...(input.targetBindingId !== undefined ? { bindingId: input.targetBindingId } : {}),
      },
    });
    if (put.ok) {
      provenanceRecorded = true;
      provenanceBlockVersion = put.block.version;
    }
  }

  return {
    ok: true,
    strategy: 'foreign_import_to_omp',
    program,
    args,
    sessionFilePath,
    sessionPath: sessionFilePath,
    ...(sourceSessionId !== undefined ? { sourceSessionId } : {}),
    sourceHeaderType: pre.headerType,
    ...(pre.title !== undefined ? { sourceTitle: pre.title } : {}),
    sourceSha256Before,
    sourceSha256After,
    sourceUnchanged: true,
    provenanceRecorded,
    ...(provenanceBlockVersion !== undefined ? { provenanceBlockVersion } : {}),
    durationMs: Date.now() - startedAt,
  };
}
