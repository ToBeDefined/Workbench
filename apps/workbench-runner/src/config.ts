import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { z } from 'zod';

export const DEFAULT_DRAIN_TIMEOUT_MS = 30_000;
export const RUNNER_STATE_DIR_MODE = 0o700;

export const RunnerConfigSchema = z.object({
  stateDir: z.string().min(1),
  controlUrl: z.string().min(1).refine((u) => {
    try {
      const url = new URL(u);
      if (url.protocol === 'wss:') return true;
      if (url.protocol === 'ws:') return ['127.0.0.1', '::1', 'localhost'].includes(url.hostname);
      return false;
    } catch {
      return false;
    }
  }, 'controlUrl must be wss:// (or loopback ws:// for local testing)'),
  deviceName: z.string().regex(/^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/),
  runnerId: z.string().min(1).optional(),
  labels: z.record(z.string(), z.string()),
  labelTags: z.array(z.string()).default([]),
  drainTimeoutMs: z.number().int().positive().default(DEFAULT_DRAIN_TIMEOUT_MS),
  allowedProjectRoots: z.array(z.string().min(1)).default([]),
  enrollTokenFile: z.string().min(1).optional(),
  tlsCaPath: z.string().min(1).optional(),
  pinnedControlCertSha256: z.string().min(16).optional(),
  reconnectBaseDelayMs: z.number().int().positive().default(500),
  reconnectMaxDelayMs: z.number().int().positive().default(15_000),
  heartbeatMs: z.number().int().nonnegative().default(15_000),
  fakeTurnDurationMs: z.number().int().positive().default(120),
});

export type RunnerConfig = z.infer<typeof RunnerConfigSchema>;

export function initRunnerStateDir(stateDir: string): string {
  const abs = path.resolve(stateDir);
  fs.mkdirSync(abs, { recursive: true, mode: RUNNER_STATE_DIR_MODE });
  fs.chmodSync(abs, RUNNER_STATE_DIR_MODE);
  const st = fs.statSync(abs);
  if ((st.mode & 0o077) !== 0) throw new Error(`state-dir permissions are not 0700: ${abs}`);
  return abs;
}

export function readEnrollTokenFile(filePath: string, options: { consumeDelete?: boolean } = {}): string {
  const abs = path.resolve(filePath);
  const raw = fs.readFileSync(abs, 'utf8').trim();
  if (!raw) throw new Error(`enroll token file is empty: ${abs}`);
  if (options.consumeDelete !== false) {
    fs.rmSync(abs, { force: true });
  }
  return raw;
}

function defaultDeviceName(): string {
  const clean = os.hostname().replace(/[^A-Za-z0-9._-]/g, '-').replace(/^[^A-Za-z0-9]+/, '');
  return clean || 'workbench-runner';
}

export function parseRunnerArgs(argv: string[], env: Record<string, string | undefined> = process.env): RunnerConfig {
  let stateDir = env.WB_RUNNER_STATE_DIR || path.join(os.homedir(), '.workbench-runner');
  let controlUrl = env.WB_CONTROL_URL || '';
  let deviceName = defaultDeviceName();
  let drainTimeoutMs = DEFAULT_DRAIN_TIMEOUT_MS;
  let enrollTokenFile: string | undefined;
  let tlsCaPath: string | undefined;
  let pinnedControlCertSha256: string | undefined;
  let allowedProjectRoots: string[] = env.WB_RUNNER_ALLOWED_ROOTS ? env.WB_RUNNER_ALLOWED_ROOTS.split(path.delimiter).filter(Boolean) : [];
  let reconnectBaseDelayMs = 500;
  let fakeTurnDurationMs = env.WB_RUNNER_FAKE_TURN_MS ? Number(env.WB_RUNNER_FAKE_TURN_MS) : 120;
  const labelEntries: string[] = [];
  const labelTags: string[] = [];
  const labels: Record<string, string> = {};

  const requireValue = (i: number, flag: string): string => {
    const v = argv[i + 1];
    if (v === undefined || v.startsWith('--')) throw new Error(`missing value for ${flag}`);
    return v;
  };

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--state-dir') stateDir = requireValue(i++, arg);
    else if (arg === '--control-url') controlUrl = requireValue(i++, arg);
    else if (arg === '--device-name') deviceName = requireValue(i++, arg);
    else if (arg === '--drain-timeout-ms') drainTimeoutMs = Number(requireValue(i++, arg));
    else if (arg === '--enroll-token-file') enrollTokenFile = requireValue(i++, arg);
    else if (arg === '--tls-ca-path' || arg === '--tls-ca') tlsCaPath = requireValue(i++, arg);
    else if (arg === '--pin-cert-sha256') pinnedControlCertSha256 = requireValue(i++, arg);
    else if (arg === '--allowed-root') allowedProjectRoots.push(requireValue(i++, arg));
    else if (arg === '--reconnect-base-delay-ms') reconnectBaseDelayMs = Number(requireValue(i++, arg));
    else if (arg === '--fake-turn-ms') fakeTurnDurationMs = Number(requireValue(i++, arg));
    else if (arg === '--label') {
      const kv = requireValue(i++, arg);
      const eq = kv.indexOf('=');
      if (eq <= 0) labelTags.push(kv);
      else labels[kv.slice(0, eq).trim()] = kv.slice(eq + 1).trim();
      labelEntries.push(kv);
    } else if (arg === '--help' || arg === '-h') {
      continue;
    } else {
      throw new Error(`unknown runner argument: ${arg}`);
    }
  }

  const raw: Record<string, unknown> = {
    stateDir,
    controlUrl,
    deviceName,
    labels,
    labelTags,
    drainTimeoutMs,
    allowedProjectRoots,
    reconnectBaseDelayMs,
    fakeTurnDurationMs,
  };
  if (enrollTokenFile !== undefined) raw.enrollTokenFile = enrollTokenFile;
  if (tlsCaPath !== undefined) raw.tlsCaPath = tlsCaPath;
  if (pinnedControlCertSha256 !== undefined) raw.pinnedControlCertSha256 = pinnedControlCertSha256;
  if (env.WB_RUNNER_ID) raw.runnerId = env.WB_RUNNER_ID;

  return RunnerConfigSchema.parse(raw);
}

export function loadRunnerTlsCa(config: RunnerConfig): string | Buffer | undefined {
  if (!config.tlsCaPath) return undefined;
  return fs.readFileSync(config.tlsCaPath, 'utf8');
}
