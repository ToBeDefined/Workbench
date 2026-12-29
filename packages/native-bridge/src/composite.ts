import fs from 'node:fs';
import path from 'node:path';
import { SidecarClient, resolveSidecarBinaryPath } from './sidecar-client.js';
import { ShellAnalysisSchema, TreeHashResultSchema } from './types.js';
import type { ShellAnalysis, TreeHashResult, LogDigest } from './types.js';
import { analyzeShellCommand } from './command-analyzer-ts.js';
import { digestText as tsDigestText, digestFile as tsDigestFile } from './log-digester-ts.js';
import { computeTreeHash as tsComputeTreeHash } from './tree-hasher-ts.js';
import { RustLogDigestSchema, toCoreLogDigest } from './log-digester-rust.js';
import type { RustLogDigest, RootCauseGroup } from './log-digester-rust.js';

export type AccelerationEngine = 'rust' | 'ts-fallback';

export interface EngineMeta {
  _engine: AccelerationEngine;
  durationMs: number;
  nativeDurationMs?: number | undefined;
  fallbackReason?: string | undefined;
}

export type NativeCommandResult = ShellAnalysis & EngineMeta;
export type NativeLogResult = LogDigest & EngineMeta & {
  errorCount?: number | undefined;
  warningCount?: number | undefined;
  rootCauses?: RootCauseGroup[] | undefined;
};
export type NativeTreeResult = TreeHashResult & EngineMeta;

export interface MethodBridgeStats {
  rust: number;
  tsFallback: number;
  reasons: Record<string, number>;
}

export interface NativeBridgeStats {
  total: number;
  rust: number;
  tsFallback: number;
  fallbackRate: number;
  byMethod: Record<string, MethodBridgeStats>;
}

export interface NativeBridgeOptions {
  sidecarPath?: string | undefined;
  binaryPath?: string | undefined;
  env?: Record<string, string | undefined> | undefined;
  requestTimeoutMs?: number | undefined;
  fallbackCooldownMs?: number | undefined;
  client?: SidecarClient | undefined;
}

export class NativeAccelerationRequiredError extends Error {
  readonly code: string;
  readonly causeReason?: string | undefined;
  constructor(code: string, message: string, causeReason?: string) {
    super(message);
    this.name = 'NativeAccelerationRequiredError';
    this.code = code;
    if (causeReason !== undefined) this.causeReason = causeReason;
  }
}

export function getAccelerationMode(env: Record<string, string | undefined> = process.env): 'auto' | 'required' | 'off' {
  const raw = String(env.WB_NATIVE_ACCELERATION ?? 'auto').trim().toLowerCase();
  if (raw === 'required' || raw === 'off') return raw;
  return 'auto';
}

function logCoreFromRust(r: RustLogDigest): NativeLogResult {
  const core = toCoreLogDigest(r);
  const out: NativeLogResult = {
    ...core,
    _engine: 'rust',
    durationMs: 0,
    errorCount: r.errorCount,
    warningCount: r.warningCount,
    rootCauses: r.rootCauses,
  };
  return out;
}

export class NativeBridge {
  readonly sidecarPath: string;
  private readonly client: SidecarClient;
  private readonly opts: NativeBridgeOptions;
  private readonly requestTimeoutMs: number;
  private readonly fallbackCooldownMs: number;
  private autoBackoffUntil = 0;
  private readonly stats: NativeBridgeStats = {
    total: 0,
    rust: 0,
    tsFallback: 0,
    fallbackRate: 0,
    byMethod: {},
  };

  constructor(opts: NativeBridgeOptions = {}) {
    this.opts = opts;
    this.sidecarPath = opts.sidecarPath ?? opts.binaryPath ?? (opts.client ? opts.client.binary : resolveSidecarBinaryPath());
    this.requestTimeoutMs = opts.requestTimeoutMs ?? 10_000;
    this.fallbackCooldownMs = opts.fallbackCooldownMs ?? 2_000;
    this.client = opts.client ?? new SidecarClient({
      binaryPath: this.sidecarPath,
      requestTimeoutMs: this.requestTimeoutMs,
      crashThreshold: 3,
    });
  }

  getClient(): SidecarClient {
    return this.client;
  }

  getCurrentPid(): number | null {
    return this.client.currentPid;
  }

  private mode(): 'auto' | 'required' | 'off' {
    if (this.opts.env && 'WB_NATIVE_ACCELERATION' in this.opts.env) {
      return getAccelerationMode(this.opts.env);
    }
    return getAccelerationMode(process.env);
  }

  private bumpStats(method: string, engine: AccelerationEngine, reason?: string): void {
    this.stats.total += 1;
    let ms = this.stats.byMethod[method];
    if (!ms) {
      ms = { rust: 0, tsFallback: 0, reasons: {} };
      this.stats.byMethod[method] = ms;
    }
    if (engine === 'rust') {
      this.stats.rust += 1;
      ms.rust += 1;
    } else {
      this.stats.tsFallback += 1;
      ms.tsFallback += 1;
      const rKey = reason ?? 'unspecified';
      ms.reasons[rKey] = (ms.reasons[rKey] ?? 0) + 1;
    }
    this.stats.fallbackRate = this.stats.total > 0 ? this.stats.tsFallback / this.stats.total : 0;
  }

  getStats(): NativeBridgeStats {
    return structuredClone(this.stats);
  }

  private shouldUseTsFallback(): { yes: boolean; reason?: string } {
    const m = this.mode();
    if (m === 'off') return { yes: true, reason: 'acceleration_off' };
    if (m === 'required') return { yes: false };

    // auto mode: cool-down window after failure or observed sidecar crash prevents thrash respawns.
    if (Date.now() < this.autoBackoffUntil) return { yes: true, reason: 'circuit_backoff_cooldown' };
    if (this.client.consecutiveCrashes > 0) {
      this.autoBackoffUntil = Date.now() + this.fallbackCooldownMs;
      return { yes: true, reason: 'sidecar_crash_detected_backoff' };
    }
    if (!this.opts.client && !fs.existsSync(this.sidecarPath)) {
      return { yes: true, reason: 'sidecar_binary_missing' };
    }
    return { yes: false };
  }

  private onNativeFailure(method: string): string {
    this.autoBackoffUntil = Date.now() + this.fallbackCooldownMs;
    return `native_${method}_failed`;
  }

  private wrapNativeError(method: string, err: unknown): NativeAccelerationRequiredError {
    const detail = err instanceof Error ? err.message : String(err);
    return new NativeAccelerationRequiredError(
      'native_required_call_failed',
      `WB_NATIVE_ACCELERATION=required but ${method} failed on Rust sidecar: ${detail}`,
      detail.slice(0, 300),
    );
  }

  private assertRequiredBinaryPresent(): void {
    if (!this.opts.client && !fs.existsSync(this.sidecarPath)) {
      throw new NativeAccelerationRequiredError(
        'native_required_missing_binary',
        `WB_NATIVE_ACCELERATION=required but sidecar binary does not exist at ${this.sidecarPath}`,
      );
    }
  }

  async analyzeCommand(cmd: string): Promise<NativeCommandResult> {
    return this.analyzeCmd(cmd);
  }

  async analyzeCmd(cmd: string): Promise<NativeCommandResult> {
    const method = 'cmd.analyze';
    const t0 = performance.now();
    const pre = this.shouldUseTsFallback();
    if (pre.yes) {
      const ts = analyzeShellCommand(cmd);
      this.bumpStats(method, 'ts-fallback', pre.reason);
      return { ...ts, _engine: 'ts-fallback', durationMs: performance.now() - t0, fallbackReason: pre.reason };
    }

    try {
      this.assertRequiredBinaryPresent();
      const env = await this.client.request(method, { source: cmd }, { timeoutMs: this.requestTimeoutMs });
      const core = ShellAnalysisSchema.parse(env.result);
      this.autoBackoffUntil = 0;
      const dur = performance.now() - t0;
      const nativeMs = typeof (env as unknown as Record<string, unknown>).durationMs === 'number'
        ? ((env as unknown as Record<string, unknown>).durationMs as number)
        : undefined;
      this.bumpStats(method, 'rust');
      const out: NativeCommandResult = { ...core, _engine: 'rust', durationMs: dur };
      if (nativeMs !== undefined) out.nativeDurationMs = nativeMs;
      return out;
    } catch (err) {
      if (err instanceof NativeAccelerationRequiredError) throw err;
      if (this.mode() === 'required') throw this.wrapNativeError(method, err);
      const reason = this.onNativeFailure(method);
      const ts = analyzeShellCommand(cmd);
      this.bumpStats(method, 'ts-fallback', reason);
      return { ...ts, _engine: 'ts-fallback', durationMs: performance.now() - t0, fallbackReason: reason };
    }
  }

  async digestText(text: string): Promise<NativeLogResult> {
    return this.digestLogText(text);
  }

  async digestLogText(text: string): Promise<NativeLogResult> {
    const method = 'log.digestText';
    const t0 = performance.now();
    const pre = this.shouldUseTsFallback();
    const tooLarge = Buffer.byteLength(text, 'utf8') > 4 * 1024 * 1024;
    if (pre.yes || tooLarge) {
      if (tooLarge && this.mode() === 'required') {
        throw new NativeAccelerationRequiredError('native_required_text_too_large', 'log.digestText inline text > 4 MiB refused; use digestFile so Rust streams from disk');
      }
      const reason = pre.reason ?? 'inline_text_over_4mb_use_file_streaming';
      const ts = tsDigestText(text);
      this.bumpStats(method, 'ts-fallback', reason);
      return {
        ...ts,
        _engine: 'ts-fallback',
        durationMs: performance.now() - t0,
        fallbackReason: reason,
        errorCount: ts.diagnostics.filter((d) => d.severity === 'error').length,
        warningCount: ts.diagnostics.filter((d) => d.severity === 'warning').length,
      };
    }

    try {
      this.assertRequiredBinaryPresent();
      const env = await this.client.request(method, { text }, { timeoutMs: this.requestTimeoutMs });
      const raw = env.result as Record<string, unknown>;
      if (raw && typeof raw.error === 'string') throw new Error(raw.error);
      const rustParsed = RustLogDigestSchema.parse(raw);
      this.autoBackoffUntil = 0;
      const base = logCoreFromRust(rustParsed);
      base.durationMs = performance.now() - t0;
      this.bumpStats(method, 'rust');
      return base;
    } catch (err) {
      if (err instanceof NativeAccelerationRequiredError) throw err;
      if (this.mode() === 'required') throw this.wrapNativeError(method, err);
      const reason = this.onNativeFailure(method);
      const ts = tsDigestText(text);
      this.bumpStats(method, 'ts-fallback', reason);
      return {
        ...ts,
        _engine: 'ts-fallback',
        durationMs: performance.now() - t0,
        fallbackReason: reason,
        errorCount: ts.diagnostics.filter((d) => d.severity === 'error').length,
        warningCount: ts.diagnostics.filter((d) => d.severity === 'warning').length,
      };
    }
  }

  async digestFile(filePath: string, maxBytes?: number): Promise<NativeLogResult> {
    return this.digestLogFile(filePath, maxBytes);
  }

  async digestLogFile(filePath: string, maxBytes?: number): Promise<NativeLogResult> {
    const method = 'log.digestFile';
    const t0 = performance.now();
    const abs = path.resolve(filePath);
    const pre = this.shouldUseTsFallback();
    if (pre.yes) {
      const ts = await tsDigestFile(abs, maxBytes);
      this.bumpStats(method, 'ts-fallback', pre.reason);
      return {
        ...ts,
        _engine: 'ts-fallback',
        durationMs: performance.now() - t0,
        fallbackReason: pre.reason,
        errorCount: ts.diagnostics.filter((d) => d.severity === 'error').length,
        warningCount: ts.diagnostics.filter((d) => d.severity === 'warning').length,
      };
    }

    try {
      this.assertRequiredBinaryPresent();
      const params: Record<string, unknown> = { filePath: abs };
      if (maxBytes !== undefined) params.maxBytes = maxBytes;
      const env = await this.client.request(method, params, { timeoutMs: this.requestTimeoutMs });
      const raw = env.result as Record<string, unknown>;
      if (raw && typeof raw.error === 'string') throw new Error(raw.error);
      const rustParsed = RustLogDigestSchema.parse(raw);
      if (rustParsed.ioError) throw new Error(rustParsed.ioError);
      this.autoBackoffUntil = 0;
      const base = logCoreFromRust(rustParsed);
      base.durationMs = performance.now() - t0;
      this.bumpStats(method, 'rust');
      return base;
    } catch (err) {
      if (err instanceof NativeAccelerationRequiredError) throw err;
      if (this.mode() === 'required') throw this.wrapNativeError(method, err);
      const reason = this.onNativeFailure(method);
      const ts = await tsDigestFile(abs, maxBytes);
      this.bumpStats(method, 'ts-fallback', reason);
      return {
        ...ts,
        _engine: 'ts-fallback',
        durationMs: performance.now() - t0,
        fallbackReason: reason,
        errorCount: ts.diagnostics.filter((d) => d.severity === 'error').length,
        warningCount: ts.diagnostics.filter((d) => d.severity === 'warning').length,
      };
    }
  }

  async computeTreeHash(worktree: string, opts: { writeObjects?: boolean; excludes?: string[] } = {}): Promise<NativeTreeResult> {
    const method = 'tree.compute';
    const t0 = performance.now();
    const abs = path.resolve(worktree);
    const pre = this.shouldUseTsFallback();
    if (pre.yes) {
      const ts = await tsComputeTreeHash(abs);
      this.bumpStats(method, 'ts-fallback', pre.reason);
      return { ...ts, _engine: 'ts-fallback', durationMs: performance.now() - t0, fallbackReason: pre.reason };
    }

    try {
      this.assertRequiredBinaryPresent();
      const params: Record<string, unknown> = { worktree: abs, objectFormat: 'sha1', verifyGit: opts.excludes ? false : true };
      if (opts.writeObjects !== undefined) params.writeObjects = opts.writeObjects;
      if (opts.excludes !== undefined) params.excludes = opts.excludes;
      const env = await this.client.request(method, params, { timeoutMs: this.requestTimeoutMs });
      const raw = env.result as Record<string, unknown>;
      if (raw && typeof raw.error === 'string') throw new Error(raw.error);
      const core = TreeHashResultSchema.parse({ treeOid: raw?.treeOid, fileCount: raw?.fileCount });
      this.autoBackoffUntil = 0;
      this.bumpStats(method, 'rust');
      return { ...core, _engine: 'rust', durationMs: performance.now() - t0 };
    } catch (err) {
      if (err instanceof NativeAccelerationRequiredError) throw err;
      if (this.mode() === 'required') throw this.wrapNativeError(method, err);
      const reason = this.onNativeFailure(method);
      const ts = await tsComputeTreeHash(abs);
      this.bumpStats(method, 'ts-fallback', reason);
      return { ...ts, _engine: 'ts-fallback', durationMs: performance.now() - t0, fallbackReason: reason };
    }
  }

  close(): Promise<void> {
    return this.client.close();
  }
}

export function createNativeBridge(opts: NativeBridgeOptions = {}): NativeBridge {
  return new NativeBridge(opts);
}
