import fs from 'node:fs';
import path from 'node:path';
import { spawn } from 'node:child_process';
import type { ChildProcess } from 'node:child_process';
import {
  GlabError,
  GlabHttpError,
  GlabPaginationLimitError,
  GlabRateLimitError,
  GlabTimeoutError,
  UnknownMutationOutcomeError,
  parseHttpStatusCode,
  parseRetryAfterMs,
} from './errors.js';
import { buildProjectEndpoint, buildRawFieldArgs, type QueryParams } from './fields.js';

export { encodeProjectPath, buildProjectEndpoint, buildRawFieldArgs } from './fields.js';
export {
  GlabError,
  GlabHttpError,
  GlabPaginationLimitError,
  GlabRateLimitError,
  GlabTimeoutError,
  UnknownMutationOutcomeError,
  redactGlabText,
} from './errors.js';

export interface GlabJsonOptions {
  method: string;
  endpoint: string;
  query?: QueryParams | undefined;
  bodyJson?: unknown;
  hostname?: string | undefined;
  timeoutMs?: number | undefined;
}

export interface GlabUploadOptions {
  projectPath: string | number;
  filePath: string;
  hostname?: string | undefined;
  timeoutMs?: number | undefined;
  endpointSuffix?: string | undefined;
}

export interface GlabPaginatedOptions {
  endpoint: string;
  query?: QueryParams | undefined;
  hostname?: string | undefined;
  method?: string | undefined;
  timeoutMs?: number | undefined;
  maxTotalBytes?: number | undefined;
  maxObjects?: number | undefined;
  maxDurationMs?: number | undefined;
}

export type SpawnLike = (command: string, args: string[], opts: {
  cwd?: string | undefined;
  env: Record<string, string | undefined>;
  shell: false;
  stdio: ['pipe', 'pipe', 'pipe'];
}) => ChildProcess;

export interface GlabRunnerOptions {
  glabBin?: string | undefined;
  argsPrefix?: string[] | undefined;
  cwd?: string | undefined;
  envExtra?: Record<string, string> | undefined;
  ratePerSecond?: number | undefined;
  maxConcurrent?: number | undefined;
  maxGet429Retries?: number | undefined;
  maxGet5xxRetries?: number | undefined;
  maxGetTimeoutRetries?: number | undefined;
  defaultTimeoutMs?: number | undefined;
  maxJsonBytes?: number | undefined;
  maxBackoffMs?: number | undefined;
  jitterRatio?: number | undefined;
  sleepFn?: ((ms: number) => Promise<void>) | undefined;
  nowFn?: (() => number) | undefined;
  randomFn?: (() => number) | undefined;
  spawnImpl?: SpawnLike | undefined;
}

interface HostBucket {
  tokens: number;
  lastRefillMs: number;
  inFlight: number;
  waiters: Array<() => void>;
}

interface RunResult {
  exitCode: number | null;
  signal: NodeJS.Signals | null;
  timedOut: boolean;
  outputOverflow: boolean;
  stdout: string;
  stderr: string;
  spawnError?: Error;
}

const MAX_STDERR_CAPTURE = 1024 * 1024;

export class GlabRunner {
  readonly glabBin: string;
  readonly argsPrefix: string[];
  readonly opts: GlabRunnerOptions;
  private readonly buckets = new Map<string, HostBucket>();
  private readonly maxConcurrent: number;
  private readonly ratePerSecond: number;
  private readonly burstCapacity: number;
  private readonly maxGet429Retries: number;
  private readonly maxGet5xxRetries: number;
  private readonly maxGetTimeoutRetries: number;
  private readonly defaultTimeoutMs: number;
  private readonly maxJsonBytes: number;
  private readonly maxBackoffMs: number;
  private readonly jitterRatio: number;
  private readonly sleepFn: (ms: number) => Promise<void>;
  private readonly nowFn: () => number;
  private readonly randomFn: () => number;
  private readonly spawnImpl: SpawnLike;

  constructor(options: GlabRunnerOptions = {}) {
    this.opts = options;
    this.glabBin = options.glabBin ?? 'glab';
    this.argsPrefix = options.argsPrefix ? [...options.argsPrefix] : [];
    this.ratePerSecond = Math.max(0.1, options.ratePerSecond ?? 10);
    this.burstCapacity = Math.max(1, this.ratePerSecond);
    this.maxConcurrent = Math.max(1, Math.floor(options.maxConcurrent ?? 4));
    this.maxGet429Retries = Math.max(0, Math.floor(options.maxGet429Retries ?? 3));
    this.maxGet5xxRetries = Math.max(0, Math.floor(options.maxGet5xxRetries ?? 2));
    this.maxGetTimeoutRetries = Math.max(0, Math.floor(options.maxGetTimeoutRetries ?? 1));
    this.defaultTimeoutMs = options.defaultTimeoutMs ?? 30_000;
    this.maxJsonBytes = options.maxJsonBytes ?? 16 * 1024 * 1024;
    this.maxBackoffMs = options.maxBackoffMs ?? 30_000;
    this.jitterRatio = options.jitterRatio ?? 0.2;
    this.sleepFn = options.sleepFn ?? ((ms) => new Promise<void>((resolve) => {
      const t = setTimeout(resolve, Math.max(0, ms));
      t.unref?.();
    }));
    this.nowFn = options.nowFn ?? Date.now;
    this.randomFn = options.randomFn ?? Math.random;
    this.spawnImpl = options.spawnImpl ?? ((cmd, args, o) => spawn(cmd, args, o) as ChildProcess);
  }

  private getBucket(hostKey: string): HostBucket {
    let b = this.buckets.get(hostKey);
    if (!b) {
      b = { tokens: this.burstCapacity, lastRefillMs: this.nowFn(), inFlight: 0, waiters: [] };
      this.buckets.set(hostKey, b);
    }
    return b;
  }

  private async acquireSlot(hostKey: string): Promise<() => void> {
    const b = this.getBucket(hostKey);
    if (b.inFlight >= this.maxConcurrent) {
      await new Promise<void>((resolve) => { b.waiters.push(resolve); });
    } else {
      b.inFlight += 1;
    }
    let released = false;
    return () => {
      if (released) return;
      released = true;
      const next = b.waiters.shift();
      if (next) next();
      else b.inFlight = Math.max(0, b.inFlight - 1);
    };
  }

  private refillTokens(b: HostBucket): void {
    const now = this.nowFn();
    const elapsedMs = Math.max(0, now - b.lastRefillMs);
    b.tokens = Math.min(this.burstCapacity, b.tokens + (elapsedMs / 1000) * this.ratePerSecond);
    b.lastRefillMs = now;
  }

  private async acquireToken(hostKey: string): Promise<void> {
    const b = this.getBucket(hostKey);
    for (let i = 0; i < 1000; i++) {
      this.refillTokens(b);
      if (b.tokens >= 1) {
        b.tokens -= 1;
        return;
      }
      const deficit = Math.max(0.001, 1 - b.tokens);
      const waitMs = Math.max(1, Math.ceil((deficit / this.ratePerSecond) * 1000));
      await this.sleepFn(waitMs);
    }
  }

  private buildEnv(): Record<string, string | undefined> {
    const env: Record<string, string | undefined> = {
      ...process.env,
      ...this.opts.envExtra,
      GIT_TERMINAL_PROMPT: '0',
      GLAB_CHECK_UPDATE: '0',
      NO_COLOR: '1',
    };
    delete env.GLAB_DEBUG_HTTP;
    return env;
  }

  private collectSecrets(): string[] {
    const secrets: string[] = [];
    const envKeys = ['GITLAB_TOKEN', 'GLAB_TOKEN', 'GITLAB_PRIVATE_TOKEN', 'GITLAB_ACCESS_TOKEN', 'CI_JOB_TOKEN', 'OAUTH_TOKEN'];
    for (const k of envKeys) {
      const v = process.env[k] ?? this.opts.envExtra?.[k];
      if (typeof v === 'string' && v.length >= 4) secrets.push(v);
    }
    for (const [k, v] of Object.entries(this.opts.envExtra ?? {})) {
      if (/TOKEN|SECRET|PASSWORD/i.test(k) && typeof v === 'string' && v.length >= 4) secrets.push(v);
    }
    return Array.from(new Set(secrets));
  }

  private runProcess(args: string[], opts: { stdinText?: string | undefined; timeoutMs: number; maxBytes: number }): Promise<RunResult> {
    return new Promise<RunResult>((resolve) => {
      const env = this.buildEnv();
      let child: ChildProcess;
      try {
        child = this.spawnImpl(this.glabBin, [...this.argsPrefix, ...args], {
          cwd: this.opts.cwd,
          env,
          shell: false,
          stdio: ['pipe', 'pipe', 'pipe'],
        });
      } catch (err) {
        resolve({
          exitCode: null, signal: null, timedOut: false, outputOverflow: false, stdout: '', stderr: '',
          spawnError: err as Error,
        });
        return;
      }

      let stdout = '';
      let stderr = '';
      let stdoutBytes = 0;
      let stderrBytes = 0;
      let timedOut = false;
      let outputOverflow = false;
      let spawnError: Error | undefined;
      let settled = false;

      const timer = setTimeout(() => {
        if (settled) return;
        timedOut = true;
        try { child.kill('SIGKILL'); } catch { /* ignore */ }
      }, opts.timeoutMs);

      const finish = (code: number | null, signal: NodeJS.Signals | null) => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        resolve({
          exitCode: code,
          signal,
          timedOut,
          outputOverflow,
          stdout,
          stderr,
          ...(spawnError !== undefined ? { spawnError } : {}),
        });
      };

      child.on('error', (err) => {
        spawnError = err;
      });
      child.on('close', (code, signal) => {
        finish(code, signal);
      });

      child.stdout?.setEncoding('utf8');
      child.stderr?.setEncoding('utf8');
      child.stdout?.on('data', (chunk: string) => {
        stdoutBytes += Buffer.byteLength(chunk, 'utf8');
        if (stdoutBytes > opts.maxBytes) {
          outputOverflow = true;
          if (!child.killed) {
            try { child.kill('SIGKILL'); } catch { /* ignore */ }
          }
          return;
        }
        stdout += chunk;
      });
      child.stderr?.on('data', (chunk: string) => {
        stderrBytes += Buffer.byteLength(chunk, 'utf8');
        if (stderrBytes <= MAX_STDERR_CAPTURE) stderr += chunk;
      });

      child.stdin?.on('error', () => { /* EPIPE when child exits early */ });
      try {
        if (opts.stdinText !== undefined) child.stdin?.write(opts.stdinText);
        child.stdin?.end();
      } catch { /* ignore broken pipe */ }
    });
  }

  private withJitter(baseDelayMs: number): number {
    const j = Math.max(0, this.jitterRatio);
    const mult = 1 - j / 2 + this.randomFn() * j;
    return Math.max(1, Math.min(this.maxBackoffMs, Math.round(baseDelayMs * mult)));
  }

  private isIdempotentMethod(method: string): boolean {
    const m = method.toUpperCase();
    return m === 'GET' || m === 'HEAD';
  }

  private makeFailureError(
    args: string[],
    info: { method: string; endpoint: string; timeoutMs: number },
    r: RunResult,
  ): Error {
    const secrets = this.collectSecrets();
    const combined = `${r.stderr}\n${r.stdout}`;
    const status = parseHttpStatusCode(combined);
    const retryAfterMs = parseRetryAfterMs(combined);
    const common = {
      method: info.method,
      endpoint: info.endpoint,
      stderr: r.stderr,
      stdout: r.stdout,
      argv: args,
      secrets,
    };

    if (r.outputOverflow) {
      return new GlabHttpError(`glab api ${info.method} ${info.endpoint} response exceeded byte cap`, {
        ...common, code: 'GITLAB_RESPONSE_TOO_LARGE', reasonCode: 'response_byte_cap_exceeded', retryable: false,
      });
    }

    if (r.spawnError) {
      return new GlabHttpError(`failed to spawn glab binary '${this.glabBin}': ${String(r.spawnError.message)}`, {
        ...common, code: 'GLAB_SPAWN_ERROR', reasonCode: 'glab_spawn_failed', retryable: false, cause: r.spawnError,
      });
    }

    if (this.isIdempotentMethod(info.method)) {
      if (status === 429) {
        return new GlabRateLimitError(
          `GitLab API 限流 (rate limit 429) on GET ${info.endpoint}${retryAfterMs !== undefined ? `; Retry-After=${retryAfterMs}ms` : ''}`,
          { ...common, ...(retryAfterMs !== undefined ? { retryAfterMs, details: { retryAfterMs } } : {}) },
        );
      }
      if (r.timedOut) {
        return new GlabTimeoutError(`glab api GET ${info.endpoint} timed out after ${info.timeoutMs}ms`, { ...common, retryable: true });
      }
      return new GlabHttpError(`glab api GET ${info.endpoint} failed (${status !== undefined ? `HTTP ${status}` : `exit ${String(r.exitCode)} signal ${String(r.signal)}`})`, {
        ...common,
        ...(status !== undefined ? { statusCode: status } : {}),
        retryable: status !== undefined && status >= 500,
      });
    }

    if (status === 429 && !r.timedOut) {
      return new GlabRateLimitError(
        `GitLab API 限流 (rate limit 429) on mutation ${info.method} ${info.endpoint}; 不盲重试非幂等写请求 (no blind retry)`,
        { ...common, ...(retryAfterMs !== undefined ? { retryAfterMs } : {}), retryable: false },
      );
    }

    if (status !== undefined && status >= 400 && status < 500 && !r.timedOut) {
      return new GlabHttpError(`glab api ${info.method} ${info.endpoint} rejected with HTTP ${status}`, {
        ...common, statusCode: status, reasonCode: `gitlab_http_${status}`, retryable: false,
      });
    }

    return new UnknownMutationOutcomeError({
      method: info.method,
      endpoint: info.endpoint,
      ...(r.timedOut ? { timeoutMs: info.timeoutMs } : {}),
      ...(status !== undefined ? { statusCode: status } : {}),
      stderr: r.stderr,
      stdout: r.stdout,
      argv: args,
      secrets,
    });
  }

  private async executeRaw<T = unknown>(params: {
    method: string;
    endpoint: string;
    args: string[];
    stdinText?: string | undefined;
    hostname?: string | undefined;
    timeoutMs?: number | undefined;
  }): Promise<T> {
    const method = params.method.toUpperCase();
    const idempotent = this.isIdempotentMethod(method);
    const timeoutMs = params.timeoutMs ?? this.defaultTimeoutMs;
    const hostKey = params.hostname ?? '';
    let retries429 = 0;
    let retries5xx = 0;
    let retriesTimeout = 0;

    for (;;) {
      const releaseSlot = await this.acquireSlot(hostKey);
      let r: RunResult;
      try {
        await this.acquireToken(hostKey);
        r = await this.runProcess(params.args, { stdinText: params.stdinText, timeoutMs, maxBytes: this.maxJsonBytes });
      } finally {
        releaseSlot();
      }

      const ok = !r.timedOut && !r.outputOverflow && !r.spawnError && r.exitCode === 0;
      if (ok) {
        const trimmed = r.stdout.trim();
        if (!trimmed) return null as T;
        try {
          return JSON.parse(trimmed) as T;
        } catch (err) {
          throw new GlabHttpError(`glab api ${method} ${params.endpoint} returned non-JSON output`, {
            code: 'GITLAB_INVALID_JSON',
            reasonCode: 'non_json_response',
            method,
            endpoint: params.endpoint,
            stdout: r.stdout,
            stderr: r.stderr,
            argv: params.args,
            secrets: this.collectSecrets(),
            cause: err,
            retryable: false,
          });
        }
      }

      const combined = `${r.stderr}\n${r.stdout}`;
      const status = parseHttpStatusCode(combined);
      const err = this.makeFailureError(params.args, { method, endpoint: params.endpoint, timeoutMs }, r);

      if (idempotent && !r.outputOverflow && !r.spawnError) {
        if (status === 429 && retries429 < this.maxGet429Retries) {
          const retryAfterMs = parseRetryAfterMs(combined);
          const baseDelay = retryAfterMs !== undefined
            ? Math.min(retryAfterMs, this.maxBackoffMs)
            : Math.min(1000 * Math.pow(2, retries429), 10_000);
          retries429 += 1;
          await this.sleepFn(this.withJitter(baseDelay));
          continue;
        }
        if (status !== undefined && status >= 500 && retries5xx < this.maxGet5xxRetries) {
          retries5xx += 1;
          await this.sleepFn(this.withJitter(Math.min(500 * Math.pow(2, retries5xx - 1), 5_000)));
          continue;
        }
        if (r.timedOut && retriesTimeout < this.maxGetTimeoutRetries) {
          retriesTimeout += 1;
          await this.sleepFn(this.withJitter(300));
          continue;
        }
      }

      throw err;
    }
  }

  async glabJson<T = unknown>(opts: GlabJsonOptions): Promise<T> {
    if (!opts || typeof opts.endpoint !== 'string' || !opts.endpoint || opts.endpoint.includes('\0')) {
      throw new GlabError('glabJson requires a valid non-empty endpoint string', { code: 'GITLAB_INVALID_INPUT', reasonCode: 'invalid_endpoint', retryable: false });
    }
    const method = String(opts.method ?? 'GET').toUpperCase();
    const rawFieldArgs = buildRawFieldArgs(opts.query);
    const hasBody = opts.bodyJson !== undefined;
    const useInput = hasBody || (method !== 'GET' && method !== 'HEAD' && rawFieldArgs.length > 0);

    const args: string[] = ['api', opts.endpoint, '--method', method];
    if (opts.hostname) args.push('--hostname', opts.hostname);
    args.push(...rawFieldArgs);
    if (useInput) args.push('--input', '-');

    const stdinText = useInput ? (hasBody ? JSON.stringify(opts.bodyJson) : '') : undefined;

    return this.executeRaw<T>({
      method,
      endpoint: opts.endpoint,
      args,
      ...(stdinText !== undefined ? { stdinText } : {}),
      ...(opts.hostname !== undefined ? { hostname: opts.hostname } : {}),
      ...(opts.timeoutMs !== undefined ? { timeoutMs: opts.timeoutMs } : {}),
    });
  }

  async glabUpload<T = Record<string, unknown>>(opts: GlabUploadOptions): Promise<T> {
    if (!opts || typeof opts.filePath !== 'string' || !opts.filePath || opts.filePath.includes('\0')) {
      throw new GlabError('glabUpload requires a valid filePath', { code: 'GITLAB_INVALID_INPUT', reasonCode: 'invalid_upload_path', retryable: false });
    }
    const absFile = path.resolve(opts.filePath);
    if (!fs.existsSync(absFile) || !fs.statSync(absFile).isFile()) {
      throw new GlabError(`upload file does not exist or is not a regular file: ${absFile}`, { code: 'GITLAB_INVALID_INPUT', reasonCode: 'upload_file_missing', retryable: false });
    }
    const endpoint = buildProjectEndpoint(opts.projectPath, opts.endpointSuffix ?? 'uploads');

    const args: string[] = ['api', endpoint, '--method', 'POST'];
    if (opts.hostname) args.push('--hostname', opts.hostname);
    args.push('--form', `file=@${absFile}`);

    return this.executeRaw<T>({
      method: 'POST',
      endpoint,
      args,
      ...(opts.hostname !== undefined ? { hostname: opts.hostname } : {}),
      ...(opts.timeoutMs !== undefined ? { timeoutMs: opts.timeoutMs } : {}),
    });
  }

  glabPaginatedNdjson = (opts: GlabPaginatedOptions): AsyncIterable<Record<string, unknown>> => {
    const maxTotalBytes = opts.maxTotalBytes ?? 32 * 1024 * 1024;
    const maxObjects = opts.maxObjects ?? 50_000;
    const maxDurationMs = opts.maxDurationMs ?? opts.timeoutMs ?? 120_000;
    const method = (opts.method ?? 'GET').toUpperCase();

    const args: string[] = ['api', opts.endpoint, '--method', method, '--paginate', '--output', 'ndjson'];
    if (opts.hostname) args.push('--hostname', opts.hostname);
    args.push(...buildRawFieldArgs(opts.query));

    return {
      [Symbol.asyncIterator]: () => {
        const hostKey = opts.hostname ?? '';
        let child: ChildProcess | null = null;
        let releaseSlot: (() => void) | null = null;
        let pumpPromise: Promise<void> | null = null;
        let pumpDone = false;
        let consumerStopped = false;
        const outQueue: Array<{ item?: Record<string, unknown>; done?: boolean; error?: Error }> = [];
        let outWake: (() => void) | null = null;

        const pushOut = (entry: { item?: Record<string, unknown>; done?: boolean; error?: Error }) => {
          outQueue.push(entry);
          const w = outWake;
          outWake = null;
          if (w) w();
        };

        const pump = async (): Promise<void> => {
          try {
            releaseSlot = await this.acquireSlot(hostKey);
            await this.acquireToken(hostKey);
          } catch (err) {
            if (releaseSlot) { releaseSlot(); releaseSlot = null; }
            pumpDone = true;
            pushOut({ error: err as Error });
            pushOut({ done: true });
            return;
          }

          await new Promise<void>((resolvePump) => {
            let lineBuf = '';
            let totalBytes = 0;
            let objectsSeen = 0;
            let stderr = '';
            let stderrBytes = 0;
            let settled = false;
            let localFailure: Error | null = null;
            const env = this.buildEnv();

            const c = this.spawnImpl(this.glabBin, [...this.argsPrefix, ...args], {
              cwd: this.opts.cwd,
              env,
              shell: false,
              stdio: ['pipe', 'pipe', 'pipe'],
            });
            child = c;

            let timer: NodeJS.Timeout;
            const finish = (err: Error | null) => {
              if (settled) return;
              settled = true;
              clearTimeout(timer);
              if (err && !consumerStopped) pushOut({ error: err });
              pushOut({ done: true });
              resolvePump();
            };

            const onFatal = (err: Error) => {
              if (localFailure || settled) return;
              localFailure = err;
              try { c.kill('SIGKILL'); } catch { /* ignore */ }
              const forceT = setTimeout(() => finish(localFailure), 2_000);
              forceT.unref?.();
            };

            timer = setTimeout(() => {
              onFatal(new GlabPaginationLimitError(`pagination exceeded maxDurationMs=${maxDurationMs} on ${opts.endpoint}`, {
                endpoint: opts.endpoint, reasonCode: 'pagination_duration_limit', secrets: this.collectSecrets(),
              }));
            }, maxDurationMs);

            c.once('error', (err) => {
              finish(localFailure ?? new GlabHttpError(`glab paginated spawn error: ${String(err.message)}`, {
                code: 'GLAB_SPAWN_ERROR', endpoint: opts.endpoint, retryable: false, secrets: this.collectSecrets(),
              }));
            });

            c.once('close', (code, signal) => {
              if (consumerStopped) {
                finish(null);
                return;
              }
              if (localFailure) {
                finish(localFailure);
                return;
              }
              if (lineBuf.trim() && code === 0 && signal === null) {
                try {
                  const lastObj = JSON.parse(lineBuf.trim()) as Record<string, unknown>;
                  pushOut({ item: lastObj });
                } catch {
                  finish(new GlabHttpError('invalid trailing NDJSON line', {
                    code: 'GITLAB_NDJSON_PARSE_ERROR', stdout: lineBuf.slice(0, 2000), endpoint: opts.endpoint, retryable: false, secrets: this.collectSecrets(),
                  }));
                  return;
                }
                lineBuf = '';
              }
              if (code !== 0 || signal !== null) {
                const status = parseHttpStatusCode(stderr);
                if (status === 429) {
                  finish(new GlabRateLimitError(`GitLab paginated GET rate limited (429) on ${opts.endpoint}`, {
                    endpoint: opts.endpoint, stderr, secrets: this.collectSecrets(), retryable: false,
                  }));
                } else {
                  finish(new GlabHttpError(`glab paginated request failed on ${opts.endpoint} (exit ${String(code)} signal ${String(signal)})`, {
                    endpoint: opts.endpoint, stderr, ...(status !== undefined ? { statusCode: status } : {}), secrets: this.collectSecrets(), retryable: false,
                  }));
                }
                return;
              }
              finish(null);
            });

            c.stdin?.on('error', () => { /* ignore */ });
            c.stdin?.end();
            c.stdout?.setEncoding('utf8');
            c.stderr?.setEncoding('utf8');

            c.stdout?.on('data', (chunk: string) => {
              if (settled || localFailure || consumerStopped) return;
              totalBytes += Buffer.byteLength(chunk, 'utf8');
              if (totalBytes > maxTotalBytes) {
                onFatal(new GlabPaginationLimitError(`pagination exceeded maxTotalBytes=${maxTotalBytes} on ${opts.endpoint}`, {
                  endpoint: opts.endpoint, secrets: this.collectSecrets(),
                }));
                return;
              }
              lineBuf += chunk;
              if (lineBuf.length > 8 * 1024 * 1024) {
                onFatal(new GlabPaginationLimitError('single NDJSON line exceeded 8MB cap', {
                  endpoint: opts.endpoint, secrets: this.collectSecrets(),
                }));
                return;
              }
              let nl: number;
              while ((nl = lineBuf.indexOf('\n')) >= 0) {
                const line = lineBuf.slice(0, nl);
                lineBuf = lineBuf.slice(nl + 1);
                if (!line.trim()) continue;
                objectsSeen += 1;
                if (objectsSeen > maxObjects) {
                  onFatal(new GlabPaginationLimitError(`pagination exceeded maxObjects=${maxObjects} on ${opts.endpoint}`, {
                    endpoint: opts.endpoint, secrets: this.collectSecrets(),
                  }));
                  return;
                }
                try {
                  pushOut({ item: JSON.parse(line) as Record<string, unknown> });
                } catch {
                  onFatal(new GlabHttpError('invalid JSON line in glab NDJSON stream', {
                    code: 'GITLAB_NDJSON_PARSE_ERROR', reasonCode: 'ndjson_parse_failed', endpoint: opts.endpoint,
                    stdout: line.slice(0, 2000), retryable: false, secrets: this.collectSecrets(),
                  }));
                  return;
                }
              }
            });

            c.stderr?.on('data', (chunk: string) => {
              stderrBytes += Buffer.byteLength(chunk, 'utf8');
              if (stderrBytes <= MAX_STDERR_CAPTURE) stderr += chunk;
            });
          });

          if (releaseSlot) { releaseSlot(); releaseSlot = null; }
          pumpDone = true;
          const w = outWake;
          outWake = null;
          if (w) w();
        };

        return {
          async next(): Promise<IteratorResult<Record<string, unknown>>> {
            if (!pumpPromise) pumpPromise = pump();
            while (outQueue.length === 0) {
              if (pumpDone) return { done: true, value: undefined };
              await new Promise<void>((resolve) => { outWake = resolve; });
            }
            const entry = outQueue.shift()!;
            if (entry.error) throw entry.error;
            if (entry.done) return { done: true, value: undefined };
            return { done: false, value: entry.item as Record<string, unknown> };
          },
          async return(): Promise<IteratorResult<Record<string, unknown>>> {
            consumerStopped = true;
            if (child && child.exitCode === null && child.signalCode === null) {
              try { child.kill('SIGKILL'); } catch { /* ignore */ }
            }
            if (pumpPromise) {
              await Promise.race([
                pumpPromise,
                new Promise<void>((resolve) => {
                  const t = setTimeout(resolve, 2_000);
                  t.unref?.();
                }),
              ]);
            }
            return { done: true, value: undefined };
          },
        };
      },
    };
  };

  async collectPaginated(opts: GlabPaginatedOptions): Promise<Record<string, unknown>[]> {
    const out: Record<string, unknown>[] = [];
    for await (const item of this.glabPaginatedNdjson(opts)) out.push(item);
    return out;
  }
}

export function createGlabRunner(opts: GlabRunnerOptions = {}): GlabRunner {
  return new GlabRunner(opts);
}

let defaultRunner: GlabRunner | undefined;

export function getDefaultGlabRunner(): GlabRunner {
  if (!defaultRunner) defaultRunner = new GlabRunner();
  return defaultRunner;
}

export function setDefaultGlabRunnerForTests(r: GlabRunner | undefined): void {
  defaultRunner = r;
}

export function glabJson<T = unknown>(opts: GlabJsonOptions): Promise<T> {
  return getDefaultGlabRunner().glabJson<T>(opts);
}

export function glabPaginatedNdjson(opts: GlabPaginatedOptions): AsyncIterable<Record<string, unknown>> {
  return getDefaultGlabRunner().glabPaginatedNdjson(opts);
}

export function glabUpload<T = Record<string, unknown>>(opts: GlabUploadOptions): Promise<T> {
  return getDefaultGlabRunner().glabUpload<T>(opts);
}
