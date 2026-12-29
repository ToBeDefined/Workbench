import { z } from 'zod';
import { SidecarClient } from './sidecar-client.js';
import { LogDiagnosticSchema, LogFailureSchema, LogDigestSchema } from './types.js';
import type { LogDigest } from './types.js';

export const RootCauseGroupSchema = z
  .object({
    signature: z.string(),
    sampleMessage: z.string(),
    file: z.string().optional(),
    code: z.string().optional(),
    count: z.number().int().nonnegative(),
  })
  .strict();

export type RootCauseGroup = z.infer<typeof RootCauseGroupSchema>;

export const ErrorContextWindowSchema = z
  .object({
    before: z.array(z.string()),
    line: z.string(),
    after: z.array(z.string()),
  })
  .strict();

export const RustLogDigestSchema = z
  .object({
    diagnostics: z.array(LogDiagnosticSchema),
    failures: z.array(LogFailureSchema),
    tail: z.array(z.string()),
    totalLines: z.number().int().nonnegative(),
    summary: z.string(),
    signatureHash: z.string().length(64),
    algorithmVersion: z.string(),
    errorCount: z.number().int().nonnegative(),
    warningCount: z.number().int().nonnegative(),
    rootCauses: z.array(RootCauseGroupSchema),
    firstErrorContext: ErrorContextWindowSchema,
    exceptionClass: z.string().optional(),
    firstErrorCode: z.string().optional(),
    firstErrorFileRelative: z.string().optional(),
    topStackSymbol: z.string().optional(),
    bytesRead: z.number().int().nonnegative(),
    ioError: z.string().nullable().optional(),
    extraMarkers: z.array(z.string()),
  })
  .passthrough();

export type RustLogDigest = z.infer<typeof RustLogDigestSchema>;

export interface DigestLimitsInput {
  maxDiagnostics?: number;
  maxFailures?: number;
  tailLines?: number;
  contextLines?: number;
  maxLineBytes?: number;
}

export interface DigestRustCallOptions {
  limits?: DigestLimitsInput | undefined;
  timeoutMs?: number | undefined;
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

async function callDigestRpc(sidecarPath: string, method: string, params: Record<string, unknown>, timeoutMs: number): Promise<RustLogDigest> {
  const client = clientFor(sidecarPath, timeoutMs);
  const resp = await client.request(method, params, { timeoutMs });
  const raw = resp.result as Record<string, unknown> | undefined;
  if (raw && typeof raw.error === 'string') {
    throw new Error(`Rust log-digest failed: ${raw.error}`);
  }
  const parsed = RustLogDigestSchema.parse(raw);
  if (parsed.ioError) {
    throw new Error(`Rust log-digest I/O error: ${parsed.ioError}`);
  }
  return parsed;
}

export async function digestFileViaRust(
  sidecarPath: string,
  filePath: string,
  opts: DigestRustCallOptions & { maxBytes?: number | undefined } = {},
): Promise<RustLogDigest> {
  const timeoutMs = opts.timeoutMs ?? 30_000;
  const params: Record<string, unknown> = { filePath };
  if (opts.maxBytes !== undefined) params.maxBytes = opts.maxBytes;
  if (opts.limits !== undefined) params.limits = opts.limits;
  return callDigestRpc(sidecarPath, 'log.digestFile', params, timeoutMs);
}

export async function digestTextViaRust(
  sidecarPath: string,
  text: string,
  opts: DigestRustCallOptions = {},
): Promise<RustLogDigest> {
  const bytes = Buffer.byteLength(text, 'utf8');
  if (bytes > 4 * 1024 * 1024) {
    throw new Error(`digestTextViaRust refuses inline text > 4 MiB (${bytes} bytes); write to file and use digestFileViaRust so Rust streams from disk without large IPC copies`);
  }
  const timeoutMs = opts.timeoutMs ?? 15_000;
  const params: Record<string, unknown> = { text };
  if (opts.limits !== undefined) params.limits = opts.limits;
  return callDigestRpc(sidecarPath, 'log.digestText', params, timeoutMs);
}

export async function normalizeLineViaRust(sidecarPath: string, line: string, timeoutMs = 5_000): Promise<string> {
  const client = clientFor(sidecarPath, timeoutMs);
  const resp = await client.request('log.normalize', { source: line }, { timeoutMs });
  return String((resp.result as { normalized: string }).normalized);
}

export function toCoreLogDigest(d: RustLogDigest): LogDigest {
  return LogDigestSchema.parse({
    diagnostics: d.diagnostics,
    failures: d.failures,
    tail: d.tail,
    totalLines: d.totalLines,
    summary: d.summary,
    signatureHash: d.signatureHash,
    algorithmVersion: d.algorithmVersion,
  });
}

export class RustLogDigester {
  readonly sidecarPath: string;
  constructor(sidecarPath: string) {
    this.sidecarPath = sidecarPath;
  }
  digestFile(filePath: string, maxBytes?: number): Promise<RustLogDigest> {
    return digestFileViaRust(this.sidecarPath, filePath, maxBytes !== undefined ? { maxBytes } : {});
  }
  digestText(text: string): Promise<RustLogDigest> {
    return digestTextViaRust(this.sidecarPath, text);
  }
}

export async function closeLogDigestPool(): Promise<void> {
  const all = Array.from(pool.values());
  pool.clear();
  await Promise.all(all.map((c) => c.close().catch(() => undefined)));
}
