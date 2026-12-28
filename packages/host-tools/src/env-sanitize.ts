export const ACP_ENV_NAME_RE = /^[A-Za-z_][A-Za-z0-9_]*$/;

const AMBIENT_ALLOWLIST = [
  'PATH', 'HOME', 'USER', 'LOGNAME', 'SHELL', 'LANG', 'LC_ALL', 'TMPDIR', 'TEMP', 'TMP', 'COMSPEC', 'SystemRoot', 'PATHEXT',
];

/** Env vars that allow code/preload/SSH-redirect injection or editor hang — never taken from model env. */
export const BLOCKED_MODEL_ENV_KEYS = new Set([
  'LD_PRELOAD', 'LD_LIBRARY_PATH', 'DYLD_INSERT_LIBRARIES', 'DYLD_LIBRARY_PATH', 'DYLD_FRAMEWORK_PATH', 'DYLD_FORCE_FLAT_NAMESPACE',
  'NODE_OPTIONS', 'NODE_PATH', 'BASH_ENV', 'ENV', 'PROMPT_COMMAND', 'PYTHONSTARTUP', 'PYTHONPATH', 'PERL5OPT', 'PERL5LIB', 'RUBYOPT',
  'GIT_SSH_COMMAND', 'GIT_ASKPASS', 'GIT_EXEC_PATH', 'SSH_ASKPASS', 'EDITOR', 'VISUAL', 'PAGER', 'MANPAGER', 'SYSTEMD_PAGER',
]);

const SENSITIVE_ENV_KEY_RE = /(?:token|secret|password|passwd|api_?key|apikey|auth|cookie|credential|private_?key|session)/i;

export function redactEnvEntriesForAudit(env: unknown): unknown {
  if (Array.isArray(env)) {
    return env.map((e) => {
      if (e && typeof e === 'object' && typeof (e as { name?: unknown }).name === 'string') {
        const rec = e as { name: string; value?: unknown };
        return { name: rec.name, value: SENSITIVE_ENV_KEY_RE.test(rec.name) ? '<redacted>' : rec.value };
      }
      return { redacted: true };
    });
  }
  if (env && typeof env === 'object') {
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(env as Record<string, unknown>)) {
      out[k] = SENSITIVE_ENV_KEY_RE.test(k) ? '<redacted>' : v;
    }
    return out;
  }
  return env;
}

export function redactSecretsInEnvValues(value: string): string {
  return value
    .replace(/sk-[A-Za-z0-9_-]{6,}/g, '<redacted>')
    .replace(/glpat-[A-Za-z0-9_-]{8,}/g, '<redacted>')
    .replace(/\beyJ[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{6,}\b/g, '<redacted>');
}

export type BuildTerminalEnvResult =
  | { ok: true; env: Record<string, string> }
  | { ok: false; reasonCode: string; message: string };

export function buildTerminalEnv(rawEnv: unknown, baseEnv: Record<string, string | undefined> = process.env): BuildTerminalEnvResult {
  const entries: Array<{ name: string; value: string }> = [];
  if (rawEnv !== undefined && rawEnv !== null) {
    if (Array.isArray(rawEnv)) {
      for (const item of rawEnv) {
        if (!item || typeof item !== 'object') return { ok: false, reasonCode: 'invalid_env_entry', message: 'each env item must be {name, value} object' };
        const rec = item as Record<string, unknown>;
        if (typeof rec.name !== 'string' || !ACP_ENV_NAME_RE.test(rec.name)) {
          return { ok: false, reasonCode: 'invalid_env_name', message: `invalid env variable name '${String(rec.name)}'` };
        }
        if (typeof rec.value !== 'string') {
          return { ok: false, reasonCode: 'invalid_env_value', message: `env '${rec.name}' value must be a string` };
        }
        entries.push({ name: rec.name, value: rec.value });
      }
    } else if (typeof rawEnv === 'object') {
      for (const [k, v] of Object.entries(rawEnv as Record<string, unknown>)) {
        if (!ACP_ENV_NAME_RE.test(k)) return { ok: false, reasonCode: 'invalid_env_name', message: `invalid env variable name '${k}'` };
        if (typeof v !== 'string') return { ok: false, reasonCode: 'invalid_env_value', message: `env '${k}' value must be a string` };
        entries.push({ name: k, value: v });
      }
    } else {
      return { ok: false, reasonCode: 'invalid_env', message: 'env must be an array of {name, value} entries' };
    }
  }

  const env: Record<string, string> = {};
  for (const k of AMBIENT_ALLOWLIST) {
    const v = baseEnv[k];
    if (typeof v === 'string' && v.length > 0) env[k] = v;
  }
  // Never pass ambient provider API secrets down to arbitrary terminal commands unless explicitly provided by host policy
  for (const e of entries) {
    if (BLOCKED_MODEL_ENV_KEYS.has(e.name.toUpperCase())) {
      return { ok: false, reasonCode: 'env_key_blocked', message: `env variable '${e.name}' is blocked in terminal/create for safety/non-interactive policy` };
    }
    env[e.name] = e.value;
  }

  // Forced non-interactive settings win over model-supplied env
  env.PAGER = '';
  env.GIT_PAGER = 'cat';
  env.MANPAGER = 'cat';
  env.SYSTEMD_PAGER = '';
  env.GIT_TERMINAL_PROMPT = '0';
  env.GIT_ASKPASS = '/usr/bin/false';
  env.SSH_ASKPASS = '/usr/bin/false';
  env.SSH_ASKPASS_REQUIRE = 'never';
  env.EDITOR = 'true';
  env.VISUAL = 'true';
  env.CI = '1';
  env.TERM = 'dumb';
  env.NO_COLOR = '1';
  return { ok: true, env };
}
