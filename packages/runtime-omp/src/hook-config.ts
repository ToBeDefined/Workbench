import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import type { OmpRpcDriverOptions } from './driver.js';

export const POLICY_GUARD_HOOK_FILENAME = 'policy-guard.mjs';

export const POLICY_HOOK_ENV_KEYS = [
  'WB_POLICY_HOOK_SOCK',
  'WB_POLICY_HOOK_NONCE',
  'WB_POLICY_HOOK_BINDING_ID',
  'WB_OMP_POLICY_HOOK',
] as const;

export interface PolicyHookLaunchConfigInput {
  socketPath: string;
  nonce: string;
  bindingId?: string;
  hookPath?: string;
  existingExtraArgs?: readonly string[];
  existingEnv?: Record<string, string>;
  timeoutMs?: number;
}

export interface PolicyHookLaunchConfig {
  extraArgs: string[];
  env: Record<string, string>;
  hookPath: string;
  socketPath: string;
}

export function isPolicyHookEnabled(env: Record<string, string | undefined> = process.env): boolean {
  return env.WB_OMP_POLICY_HOOK !== 'off' && env.WB_OMP_POLICY_HOOK !== '0';
}

export function resolvePolicyGuardHookPath(): string {
  const here = path.dirname(fileURLToPath(import.meta.url));
  const candidate = path.resolve(here, '../hooks', POLICY_GUARD_HOOK_FILENAME);
  if (!fs.existsSync(candidate)) {
    throw new Error(`policy-guard.mjs not found at expected location: ${candidate}`);
  }
  return fs.realpathSync(candidate);
}

export function isPolicyGuardHookPath(arg: string): boolean {
  if (!arg) return false;
  const base = path.basename(arg);
  return base === POLICY_GUARD_HOOK_FILENAME || arg.endsWith(`/${POLICY_GUARD_HOOK_FILENAME}`) || arg.endsWith(`\\${POLICY_GUARD_HOOK_FILENAME}`);
}

export function mergeHookExtraArgs(existing: readonly string[] | undefined, hookPath: string): string[] {
  const out: string[] = [];
  const list = existing ?? [];
  let hookInserted = false;
  for (let i = 0; i < list.length; i++) {
    const a = list[i]!;
    if (a === '-e' || a === '--extension') {
      const next = list[i + 1];
      if (typeof next === 'string' && isPolicyGuardHookPath(next)) {
        i += 1;
        if (!hookInserted) {
          out.push('-e', hookPath);
          hookInserted = true;
        }
        continue;
      }
      out.push(a);
      if (next !== undefined) {
        out.push(next);
        i += 1;
      }
      continue;
    }
    if ((a.startsWith('-e') && a.length > 2 && isPolicyGuardHookPath(a.slice(2))) || (a.startsWith('--extension=') && isPolicyGuardHookPath(a.slice('--extension='.length)))) {
      if (!hookInserted) {
        out.push('-e', hookPath);
        hookInserted = true;
      }
      continue;
    }
    out.push(a);
  }
  if (!hookInserted) out.push('-e', hookPath);
  return out;
}

export function buildPolicyHookLaunchConfig(input: PolicyHookLaunchConfigInput): PolicyHookLaunchConfig {
  if (!input.socketPath || typeof input.socketPath !== 'string' || !path.isAbsolute(input.socketPath)) {
    throw new Error(`Policy hook socketPath must be an absolute path: ${input.socketPath}`);
  }
  if (!input.nonce || typeof input.nonce !== 'string') {
    throw new Error('Policy hook nonce must be a non-empty string');
  }
  const socketPath = path.resolve(input.socketPath);
  const hookPath = input.hookPath ? fs.realpathSync(path.resolve(input.hookPath)) : resolvePolicyGuardHookPath();
  const extraArgs = mergeHookExtraArgs(input.existingExtraArgs, hookPath);

  const env: Record<string, string> = {
    ...input.existingEnv,
    WB_POLICY_HOOK_SOCK: socketPath,
    WB_POLICY_HOOK_NONCE: input.nonce,
    WB_OMP_POLICY_HOOK: 'on',
    ...(input.bindingId !== undefined ? { WB_POLICY_HOOK_BINDING_ID: input.bindingId } : {}),
    ...(input.timeoutMs !== undefined ? { WB_POLICY_HOOK_TIMEOUT_MS: String(input.timeoutMs) } : {}),
  };

  return { extraArgs, env, hookPath, socketPath };
}

export function applyPolicyHookToDriverOptions(
  options: OmpRpcDriverOptions,
  input: Omit<PolicyHookLaunchConfigInput, 'existingExtraArgs' | 'existingEnv'>
): OmpRpcDriverOptions {
  const cfg = buildPolicyHookLaunchConfig({
    ...input,
    existingExtraArgs: options.extraArgs ?? [],
    ...(options.env !== undefined ? { existingEnv: options.env } : {}),
  });
  return {
    ...options,
    extraArgs: cfg.extraArgs,
    env: cfg.env,
  };
}

export function buildPolicyHookDriverOptions(
  input: Omit<PolicyHookLaunchConfigInput, 'existingExtraArgs' | 'existingEnv'> & {
    baseOptions?: Omit<OmpRpcDriverOptions, 'extraArgs' | 'env'>;
    existingExtraArgs?: readonly string[];
    existingEnv?: Record<string, string>;
  }
): OmpRpcDriverOptions {
  return applyPolicyHookToDriverOptions(
    {
      ...input.baseOptions,
      extraArgs: [...(input.existingExtraArgs ?? [])],
      env: { ...input.existingEnv },
    },
    {
      socketPath: input.socketPath,
      nonce: input.nonce,
      ...(input.bindingId !== undefined ? { bindingId: input.bindingId } : {}),
      ...(input.hookPath !== undefined ? { hookPath: input.hookPath } : {}),
      ...(input.timeoutMs !== undefined ? { timeoutMs: input.timeoutMs } : {}),
    }
  );
}
