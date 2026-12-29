import fs from 'node:fs';
import path from 'node:path';
import { spawn, type ChildProcess } from 'node:child_process';
import type { StoredDeviceKey } from '@wb/protocol/key-store';
import { signChallenge } from '@wb/protocol/challenge';
import { WssClient } from '@wb/protocol/wss-client';
import type { RunnerConfig } from './config.js';
import { loadRunnerTlsCa } from './config.js';
import type { RunnerLabels } from './labels.js';

export const RUNNER_ALLOWED_METHODS = Object.freeze([
  'session.open',
  'session.send',
  'session.interrupt',
  'session.request',
  'session.respond',
  'session.close',
] as const);

export const SAFE_ENV_KEYS = Object.freeze([
  'PATH', 'HOME', 'LANG', 'LC_ALL', 'TMPDIR', 'TMP', 'TEMP', 'USER', 'LOGNAME', 'SHELL', 'TERM',
  'XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_DATA_HOME', 'OMP_HOME',
]);

export class RunnerSecurityError extends Error {
  readonly code: string;

  constructor(code: string, message: string) {
    super(message);
    this.name = 'RunnerSecurityError';
    this.code = code;
  }
}

export function isRunnerMethodAllowed(method: string): boolean {
  return (RUNNER_ALLOWED_METHODS as readonly string[]).includes(method);
}

export function assertRunnerAudience(aud: unknown, ownRunnerId: string, allowedEnrollAudience?: string): void {
  if (aud === undefined || aud === null) return;
  const expected = `runner:${ownRunnerId}`;
  if (typeof aud !== 'string' || (aud !== expected && aud !== allowedEnrollAudience)) {
    throw new RunnerSecurityError('AUDIENCE_MISMATCH', `token/command aud '${String(aud)}' is not valid for runner audience '${expected}'`);
  }
}

export function assertCwdWithinAllowedRoots(cwd: unknown, allowedProjectRoots: readonly string[]): string {
  if (typeof cwd !== 'string' || cwd.length === 0 || cwd.includes('\0')) {
    throw new RunnerSecurityError('CWD_INVALID', 'session cwd must be a non-empty absolute path');
  }
  if (!path.isAbsolute(cwd)) {
    throw new RunnerSecurityError('CWD_NOT_ABSOLUTE', `session cwd must be absolute: ${cwd}`);
  }
  let cwdReal: string;
  try {
    cwdReal = fs.realpathSync(cwd);
    const st = fs.statSync(cwdReal);
    if (!st.isDirectory()) throw new Error('not a directory');
  } catch {
    throw new RunnerSecurityError('CWD_NOT_DIRECTORY', `session cwd is not an existing directory: ${cwd}`);
  }

  const rootsReal = allowedProjectRoots.map((root) => {
    try { return fs.realpathSync(root); } catch { return null; }
  }).filter((r): r is string => r !== null);

  for (const rootReal of rootsReal) {
    if (cwdReal === rootReal || cwdReal.startsWith(rootReal + path.sep)) return cwdReal;
  }
  throw new RunnerSecurityError('CWD_OUTSIDE_ALLOWED_ROOTS', `cwd realpath ${cwdReal} is outside Runner allowedProjectRoots`);
}

export function buildSafeAgentEnv(
  extraEnvAllowlist: readonly string[] = [],
  extraEnv: Record<string, string> = {},
  baseEnv: Record<string, string | undefined> = process.env,
): Record<string, string> {
  const allow = new Set([...SAFE_ENV_KEYS, ...extraEnvAllowlist]);
  const out: Record<string, string> = {};
  for (const key of allow) {
    const v = baseEnv[key];
    if (typeof v === 'string' && key !== 'SSH_AUTH_SOCK' && key !== 'SSH_AGENT_PID') out[key] = v;
  }
  for (const key of Object.keys(baseEnv)) {
    if (key.startsWith('LC_') && typeof baseEnv[key] === 'string') out[key] = baseEnv[key]!;
  }
  for (const [k, v] of Object.entries(extraEnv)) {
    if (k === 'SSH_AUTH_SOCK' || k === 'SSH_AGENT_PID') continue;
    out[k] = v;
  }
  delete out.SSH_AUTH_SOCK;
  delete out.SSH_AGENT_PID;
  return out;
}

export function spawnSanitizedAgent(options: {
  program: string;
  args?: string[];
  cwd: string;
  allowedProjectRoots?: string[];
  extraEnvAllowlist?: string[];
  extraEnv?: Record<string, string>;
}): ChildProcess {
  if (options.allowedProjectRoots) {
    assertCwdWithinAllowedRoots(options.cwd, options.allowedProjectRoots);
  }
  const env = buildSafeAgentEnv(options.extraEnvAllowlist ?? [], options.extraEnv ?? {});
  return spawn(options.program, options.args ?? [], {
    cwd: options.cwd,
    env,
    shell: false,
    stdio: ['ignore', 'pipe', 'pipe'],
    detached: false,
  });
}

export function buildSafeGitArgv(gitArgs: readonly string[]): string[] {
  for (const a of gitArgs) {
    if (typeof a !== 'string' || a.includes('\0')) throw new RunnerSecurityError('GIT_ARG_INVALID', 'invalid NUL/non-string git argv');
    if (/^(-c|--config|.*core\.hooksPath|.*protocol\.|alias\.)/.test(a) && (a.includes('hooksPath') || a.includes('protocol.') || a.startsWith('alias.'))) {
      throw new RunnerSecurityError('GIT_ARG_FORBIDDEN', `forbidden git config override argument: ${a}`);
    }
  }
  return [
    '-c', 'core.hooksPath=/dev/null',
    '-c', 'protocol.ext.allow=never',
    '-c', 'protocol.file.allow=user',
    ...gitArgs,
  ];
}

export async function runRunnerGit(
  gitArgs: string[],
  options: { cwd: string; allowedProjectRoots: string[]; timeoutMs?: number },
): Promise<{ stdout: string; stderr: string; exitCode: number }> {
  const safeCwd = assertCwdWithinAllowedRoots(options.cwd, options.allowedProjectRoots);
  const argv = buildSafeGitArgv(gitArgs);
  const env = buildSafeAgentEnv([], { GIT_TERMINAL_PROMPT: '0', GIT_PAGER: 'cat', GIT_CONFIG_NOSYSTEM: '1' });

  return new Promise((resolve, reject) => {
    const child = spawn('git', argv, { cwd: safeCwd, env, shell: false, stdio: ['ignore', 'pipe', 'pipe'] });
    let stdout = '';
    let stderr = '';
    const timer = setTimeout(() => {
      try { child.kill('SIGKILL'); } catch { /* ignore */ }
      reject(new RunnerSecurityError('GIT_TIMEOUT', 'git command timed out'));
    }, options.timeoutMs ?? 60_000);
    timer.unref?.();
    child.stdout.on('data', (c: Buffer) => { stdout += c.toString('utf8'); });
    child.stderr.on('data', (c: Buffer) => { stderr += c.toString('utf8'); });
    child.on('error', (err) => { clearTimeout(timer); reject(err); });
    child.on('close', (code) => {
      clearTimeout(timer);
      resolve({ stdout, stderr, exitCode: code ?? -1 });
    });
  });
}

export function appendRunnerAudit(stateDir: string, entry: Record<string, unknown>): void {
  try {
    const auditPath = path.join(stateDir, 'audit.jsonl');
    fs.appendFileSync(auditPath, `${JSON.stringify({ at: Date.now(), ...entry })}\n`, { mode: 0o600 });
  } catch { /* audit write failure must never crash inbound handler loop */ }
}

export interface DialSession {
  client: WssClient;
  sendJson(msg: Record<string, unknown>): boolean;
  close(code?: number, reason?: string): void;
}

export class RunnerHandshakeError extends Error {
  readonly code: string;

  constructor(code: string, message: string) {
    super(message);
    this.name = 'RunnerHandshakeError';
    this.code = code;
  }
}

function normalizeFingerprint(fp: string): string {
  return fp.replace(/:/g, '').trim().toLowerCase();
}

export interface DialControlOnceOptions {
  config: RunnerConfig;
  deviceKey: StoredDeviceKey;
  runnerId: string;
  labels: RunnerLabels;
  runnerGeneration: number;
  enrollToken?: string | undefined;
  onMessage: (msg: Record<string, unknown>) => void;
  onClose?: ((code: number, reason: string) => void) | undefined;
  handshakeTimeoutMs?: number;
}

export async function dialControlOnce(options: DialControlOnceOptions): Promise<DialSession> {
  const { config } = options;
  const tlsCa = loadRunnerTlsCa(config);
  const u = new URL(config.controlUrl);
  if (u.protocol === 'ws:' && !['127.0.0.1', '::1', 'localhost'].includes(u.hostname)) {
    throw new RunnerHandshakeError('INSECURE_WS_FORBIDDEN', `plaintext ws:// forbidden to non-loopback ${u.hostname}`);
  }

  const client = await WssClient.connect({
    url: config.controlUrl,
    ...(tlsCa !== undefined ? { tls: { ca: tlsCa, minVersion: 'TLSv1.3' } } : {}),
    connectTimeoutMs: 8_000,
    maxFrameBytes: 4 * 1024 * 1024,
  });

  // Control public certificate pinning (first use pins, subsequent must match).
  try {
    const rawSock = client.ws as unknown as { getPeerCertificate?: (detailed: boolean) => { fingerprint256?: string; fingerprint?: string } } | null;
    const certInfo = typeof rawSock?.getPeerCertificate === 'function' ? rawSock.getPeerCertificate(true) : undefined;
    const certFpRaw = certInfo?.fingerprint256 ?? certInfo?.fingerprint;
    if (certFpRaw) {
      const certFp = normalizeFingerprint(certFpRaw);
      if (config.pinnedControlCertSha256 && certFp !== normalizeFingerprint(config.pinnedControlCertSha256)) {
        throw new RunnerHandshakeError('CONTROL_PIN_MISMATCH', 'Control TLS certificate fingerprint does not match configured pin');
      }
      const pinPath = path.join(config.stateDir, 'control-pin.json');
      if (fs.existsSync(pinPath)) {
        const saved = JSON.parse(fs.readFileSync(pinPath, 'utf8')) as { sha256?: string };
        if (saved.sha256 && normalizeFingerprint(saved.sha256) !== certFp) {
          appendRunnerAudit(config.stateDir, { event: 'control_pin_mismatch', expected: saved.sha256, actual: certFp });
          throw new RunnerHandshakeError('CONTROL_PIN_MISMATCH', 'Control TLS certificate fingerprint changed; refusing to auto-trust');
        }
      } else {
        fs.writeFileSync(pinPath, `${JSON.stringify({ sha256: certFp, pinnedAt: Date.now() })}\n`, { mode: 0o600 });
      }
    }
  } catch (err) {
    client.close(4001, 'pin_mismatch');
    throw err;
  }

  return new Promise<DialSession>((resolve, reject) => {
    let settled = false;
    let sessionActive = false;

    const timer = setTimeout(() => {
      if (settled) return;
      settled = true;
      unsubMsg();
      unsubClose();
      client.close(4000, 'handshake_timeout');
      reject(new RunnerHandshakeError('HANDSHAKE_TIMEOUT', 'Control handshake timed out'));
    }, options.handshakeTimeoutMs ?? 10_000);
    timer.unref?.();

    const unsubMsg = client.on('message', (...args: unknown[]) => {
      const raw = args[0];
      let msg: Record<string, unknown>;
      try {
        const text = typeof raw === 'string' ? raw : Buffer.isBuffer(raw) ? raw.toString('utf8') : String(raw);
        msg = JSON.parse(text) as Record<string, unknown>;
      } catch {
        return;
      }

      const type = String(msg.type ?? msg.kind ?? '');
      if (!sessionActive) {
        if (type === 'runner.challenge') {
          const challenge = (msg.challenge as { audience: string; nonce: string; exp: number } | undefined) ?? {
            audience: String(msg.audience ?? `runner:${options.runnerId}`),
            nonce: String(msg.nonce ?? ''),
            exp: Number(msg.exp ?? Date.now() + 30_000),
          };
          const expectedAud = `runner:${options.runnerId}`;
          if (challenge.audience !== expectedAud) {
            clearTimeout(timer);
            if (!settled) {
              settled = true;
              client.close(4001, 'audience_mismatch');
              reject(new RunnerHandshakeError('AUDIENCE_MISMATCH', `challenge audience ${challenge.audience} != ${expectedAud}`));
            }
            return;
          }
          const signature = signChallenge(options.deviceKey.privateKey, challenge, 'runner');
          client.sendJson({
            type: 'runner.challenge_response',
            runnerId: options.runnerId,
            challenge,
            signature,
            fingerprint: options.deviceKey.fingerprint,
            publicKeySpki: options.deviceKey.publicKeySpki,
            role: 'runner',
          });
          return;
        }
        if (type === 'runner.error' || type === 'auth_failed') {
          clearTimeout(timer);
          if (!settled) {
            settled = true;
            unsubMsg();
            unsubClose();
            client.close(1000, 'auth_rejected');
            reject(new RunnerHandshakeError(String(msg.code ?? 'AUTH_FAILED'), String(msg.message ?? 'Control rejected runner authentication')));
          }
          return;
        }
        if (type === 'runner.ready' || type === 'runner.authenticated' || type === 'runner.hello_ack') {
          if (msg.ok === false) {
            clearTimeout(timer);
            if (!settled) {
              settled = true;
              unsubMsg();
              unsubClose();
              client.close(1000, 'auth_rejected');
              reject(new RunnerHandshakeError(String(msg.code ?? 'AUTH_FAILED'), 'Control rejected runner handshake'));
            }
            return;
          }
          clearTimeout(timer);
          sessionActive = true;
          settled = true;
          const session: DialSession = {
            client,
            sendJson: (m) => client.sendJson(m),
            close: (code, reason) => client.close(code, reason),
          };
          // Re-subscribe for steady-state messages only after handshake completes.
          resolve(session);
        }
      }

      if (sessionActive) {
        options.onMessage(msg);
      }
    });

    const unsubClose = client.on('close', (...args: unknown[]) => {
      const code = Number(args[0] ?? 1006);
      const reason = String(args[1] ?? '');
      if (!settled) {
        settled = true;
        clearTimeout(timer);
        unsubMsg();
        unsubClose();
        reject(new RunnerHandshakeError('HANDSHAKE_CLOSED', `socket closed during handshake (${code} ${reason})`));
      } else {
        options.onClose?.(code, reason);
      }
    });

    const hello: Record<string, unknown> = {
      type: 'runner.hello',
      role: 'runner',
      runnerId: options.runnerId,
      generation: options.runnerGeneration,
      deviceName: config.deviceName,
      fingerprint: options.deviceKey.fingerprint,
      publicKeySpki: options.deviceKey.publicKeySpki,
      labels: options.labels,
    };
    if (options.enrollToken) hello.enrollToken = options.enrollToken;
    client.sendJson(hello);
  });
}
