import fs from 'node:fs';
import { execFile } from 'node:child_process';

export type SecretBackend =
  | { resolve(ref: string): Promise<string> | string }
  | ((ref: string) => Promise<string> | string);

export interface SecretResolverOptions {
  backend?: SecretBackend;
  env?: Record<string, string | undefined>;
  allowOsKeychain?: boolean;
  keychainRunner?: (service: string, account?: string) => Promise<string>;
}

export class SecretResolutionError extends Error {
  readonly reasonCode: string;
  readonly refLabel: string;
  constructor(reasonCode: string, refLabel: string, message: string) {
    super(message);
    this.name = 'SecretResolutionError';
    this.reasonCode = reasonCode;
    this.refLabel = refLabel;
  }
}

function callBackend(backend: SecretBackend, ref: string): Promise<string> {
  if (typeof backend === 'function') return Promise.resolve(backend(ref));
  return Promise.resolve(backend.resolve(ref));
}

function runSecurityFind(service: string, account: string | undefined): Promise<string> {
  return new Promise((resolve, reject) => {
    const argv = ['find-generic-password', '-s', service];
    if (account) argv.push('-a', account);
    argv.push('-w');
    execFile('security', argv, { timeout: 10_000, maxBuffer: 64 * 1024, shell: false }, (err, stdout) => {
      if (err) reject(new Error('keychain lookup failed'));
      else resolve(String(stdout).replace(/\r?\n$/, ''));
    });
  });
}

export function redactSecretValues(text: string, values: Iterable<string>): string {
  let out = String(text ?? '');
  const sorted = [...values].filter((v) => typeof v === 'string' && v.length >= 2).sort((a, b) => b.length - a.length);
  for (const v of sorted) {
    if (out.includes(v)) out = out.split(v).join('[REDACTED]');
  }
  return out;
}

export class ResolvedSecretEnv {
  private readonly map: Record<string, string>;
  constructor(values: Record<string, string>) {
    this.map = { ...values };
  }

  toJobEnv(): Record<string, string> {
    return { ...this.map };
  }

  redact(text: string): string {
    return redactSecretValues(text, Object.values(this.map));
  }

  toJSON(): { envKeys: string[] } {
    return { envKeys: Object.keys(this.map) };
  }
}

export class SecretRefResolver {
  private readonly opts: SecretResolverOptions;
  private readonly knownSecrets = new Set<string>();

  constructor(opts: SecretResolverOptions = {}) {
    this.opts = opts;
  }

  private remember(value: string): string {
    if (typeof value !== 'string' || value.length === 0) {
      throw new SecretResolutionError('EMPTY_SECRET', 'secret', 'resolved secret value is empty');
    }
    this.knownSecrets.add(value);
    return value;
  }

  async resolve(ref: string, secretBackend?: SecretBackend): Promise<string> {
    if (typeof ref !== 'string' || ref.trim() === '') {
      throw new SecretResolutionError('INVALID_SECRET_REF', 'ref', 'secretRef must be a non-empty string');
    }
    const trimmed = ref.trim();
    const backend = secretBackend ?? this.opts.backend;

    if (trimmed.startsWith('env:') || trimmed.startsWith('env://')) {
      const name = trimmed.replace(/^env:\/\//, '').replace(/^env:/, '').trim();
      const envMap = this.opts.env ?? process.env;
      const val = envMap[name];
      if (typeof val !== 'string') {
        throw new SecretResolutionError('SECRET_NOT_FOUND', `env:${name}`, `environment variable ${name} is not set`);
      }
      return this.remember(val);
    }

    if (trimmed.startsWith('file:')) {
      const filePath = trimmed.slice('file:'.length).replace(/^\/\//, '/');
      let st: fs.Stats;
      try {
        st = fs.statSync(filePath);
      } catch {
        throw new SecretResolutionError('SECRET_NOT_FOUND', 'file ref', 'secret file does not exist');
      }
      if (!st.isFile()) throw new SecretResolutionError('SECRET_FILE_NOT_REGULAR', 'file ref', 'secret path is not a regular file');
      if (process.platform !== 'win32' && (st.mode & 0o077) !== 0) {
        throw new SecretResolutionError('SECRET_FILE_INSECURE_MODE', 'file ref', 'secret file permissions must be 0600 (no group/world bits)');
      }
      return this.remember(fs.readFileSync(filePath, 'utf8').replace(/\r?\n$/, ''));
    }

    if (trimmed.startsWith('keychain:') || trimmed.startsWith('keychain://')) {
      if (backend) return this.remember(await callBackend(backend, trimmed));
      if (!this.opts.allowOsKeychain) {
        throw new SecretResolutionError('SECRET_BACKEND_UNAVAILABLE', 'keychain ref', 'keychain resolution requires injected secretBackend or allowOsKeychain=true');
      }
      const rest = trimmed.replace(/^keychain:\/\//, '').replace(/^keychain:/, '');
      const parts = rest.split('/').filter(Boolean).map((s) => decodeURIComponent(s));
      const service = parts[0];
      const account = parts.length > 1 ? parts.slice(1).join('/') : undefined;
      const runner = this.opts.keychainRunner ?? runSecurityFind;
      return this.remember(await runner(service, account));
    }

    if (backend) return this.remember(await callBackend(backend, trimmed));

    if (trimmed.startsWith('secret:')) {
      throw new SecretResolutionError('SECRET_BACKEND_UNAVAILABLE', trimmed.split(':')[0] + ':ref', 'secretRef requires an injected secretBackend');
    }

    if (backend) return this.remember(await callBackend(backend, trimmed));
    throw new SecretResolutionError('SECRET_BACKEND_UNAVAILABLE', 'opaque ref', 'opaque secretRef requires an injected secretBackend');
  }

  static async resolve(ref: string, secretBackend: SecretBackend): Promise<string> {
    const r = new SecretRefResolver({ backend: secretBackend });
    return r.resolve(ref, secretBackend);
  }

  async resolveEnvRefs(refs: Record<string, string>, secretBackend?: SecretBackend): Promise<ResolvedSecretEnv> {
    const out: Record<string, string> = {};
    for (const [envName, ref] of Object.entries(refs ?? {})) {
      out[envName] = await this.resolve(ref, secretBackend);
    }
    return new ResolvedSecretEnv(out);
  }

  redact(text: string): string {
    return redactSecretValues(text, this.knownSecrets);
  }

  toJSON(): { resolvedSecretCount: number } {
    return { resolvedSecretCount: this.knownSecrets.size };
  }
}
