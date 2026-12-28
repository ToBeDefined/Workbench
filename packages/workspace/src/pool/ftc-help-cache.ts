import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { spawn } from 'node:child_process';
import { canonicalRealpath } from './path-guards.js';

export interface FtcRunnerResult {
  stdout: string;
  stderr: string;
  exitCode: number | null;
  timedOut?: boolean;
  signal?: string | null;
}

export interface FtcRunnerOptions {
  cwd: string;
  timeoutMs: number;
  env: Record<string, string>;
}

export type FtcSpawnRunner = (
  program: string,
  args: readonly string[],
  options: FtcRunnerOptions,
) => Promise<FtcRunnerResult> | FtcRunnerResult;

export const defaultFtcSpawnRunner: FtcSpawnRunner = (program, args, options) => {
  return new Promise<FtcRunnerResult>((resolve) => {
    const child = spawn(program, [...args], {
      cwd: options.cwd,
      env: options.env,
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    let stdout = '';
    let stderr = '';
    let timedOut = false;
    let settled = false;
    const maxOut = 16 * 1024 * 1024;

    child.stdout?.on('data', (d) => {
      if (stdout.length < maxOut) stdout += String(d);
    });
    child.stderr?.on('data', (d) => {
      if (stderr.length < maxOut) stderr += String(d);
    });

    const timer = setTimeout(() => {
      timedOut = true;
      try { child.kill('SIGKILL'); } catch {}
    }, Math.max(100, options.timeoutMs));
    timer.unref?.();

    child.on('error', (err) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      resolve({ stdout, stderr: stderr + String(err.message ?? err), exitCode: 127, timedOut: false, signal: null });
    });
    child.on('close', (code, signal) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      resolve({ stdout, stderr, exitCode: code, timedOut, signal });
    });
  });
};

export interface ProbeFtcCapabilitiesInput {
  ftcBin: string;
  workspaceRoot: string;
  runner?: FtcSpawnRunner;
  env?: Record<string, string>;
}

export interface FtcCapabilities {
  helpTextSha256: string;
  supportsNoPush: boolean;
  supportsAll: boolean;
  supportsJson: boolean;
  localOnlyFlag: string | null;
  switchFlagHints: string[];
  createSupportsNoPush: boolean;
  addSupportsNoPush: boolean;
  switchSupportsNoPush: boolean;
  mergeSupportsContinue: boolean;
  supportsLocalOnlyInAdd: boolean;
  optionFlagsByCommand: {
    wrapper: string[];
    create: string[];
    add: string[];
    switch: string[];
    merge: string[];
  };
  helpTexts: {
    wrapper: string;
    create: string;
    add: string;
    switch: string;
    merge: string;
  };
  ftcBinRealpath: string;
  ftcBinMtimeMs: number;
  cached?: boolean;
}

const cache = new Map<string, FtcCapabilities>();

export function extractLongOptions(helpText: string): string[] {
  const m = helpText.match(/--[A-Za-z][A-Za-z0-9-]*/g);
  return m ? [...new Set(m)].sort() : [];
}

export function helpHasOption(helpText: string, flag: string): boolean {
  const flags = extractLongOptions(helpText);
  return flags.includes(flag);
}

export function clearFtcHelpCache(): void {
  cache.clear();
}

export function getFtcHelpCacheKey(ftcBin: string): { key: string; realpath: string; mtimeMs: number } {
  const realpath = canonicalRealpath(ftcBin);
  const mtimeMs = fs.statSync(realpath).mtimeMs;
  return { key: `${realpath}:${mtimeMs}`, realpath, mtimeMs };
}

export async function probeFtcCapabilities(input: ProbeFtcCapabilitiesInput): Promise<FtcCapabilities> {
  const { key, realpath, mtimeMs } = getFtcHelpCacheKey(input.ftcBin);
  const hit = cache.get(key);
  if (hit) return { ...hit, helpTexts: { ...hit.helpTexts }, optionFlagsByCommand: { ...hit.optionFlagsByCommand }, switchFlagHints: [...hit.switchFlagHints], cached: true };

  const runner = input.runner ?? defaultFtcSpawnRunner;
  const cwd = fs.existsSync(input.workspaceRoot) && fs.statSync(input.workspaceRoot).isDirectory()
    ? input.workspaceRoot
    : path.dirname(realpath);

  const baseEnv: Record<string, string> = {
    PATH: process.env.PATH || '/usr/bin:/bin',
    HOME: process.env.HOME || cwd,
    TMPDIR: process.env.TMPDIR || '/tmp',
    LANG: process.env.LANG || 'C.UTF-8',
    ...input.env,
    FTC_PLAIN: '1',
    GIT_TERMINAL_PROMPT: '0',
    FTC_WORKSPACE_ROOT: cwd,
  };
  delete baseEnv.FTC_CLI_ROOT;
  delete baseEnv.CI;

  const runHelp = async (args: string[]): Promise<string> => {
    const r = await runner(input.ftcBin, args, { cwd, timeoutMs: 20_000, env: { ...baseEnv } });
    return `${r.stdout ?? ''}\n${r.stderr ?? ''}`;
  };

  // Only read-only --help invocations; sequential deterministic order for stable call logs.
  const wrapperText = await runHelp(['--wrapper-help']);
  const createText = await runHelp(['create', '--help']);
  const addText = await runHelp(['add', '--help']);
  const switchText = await runHelp(['switch', '--help']);
  const mergeText = await runHelp(['merge', '--help']);

  const combined = [wrapperText, createText, addText, switchText, mergeText].join('\n---\n');
  const helpTextSha256 = crypto.createHash('sha256').update(combined, 'utf8').digest('hex');

  const createFlags = extractLongOptions(createText);
  const addFlags = extractLongOptions(addText);
  const switchFlags = extractLongOptions(switchText);
  const mergeFlags = extractLongOptions(mergeText);
  const wrapperFlags = extractLongOptions(wrapperText);

  const createSupportsNoPush = createFlags.includes('--no-push');
  const addSupportsNoPush = addFlags.includes('--no-push');
  const switchSupportsNoPush = switchFlags.includes('--no-push');
  const supportsAll = switchFlags.includes('--all');
  const supportsJson = wrapperFlags.includes('--json') || createFlags.includes('--json') || addFlags.includes('--json') || switchFlags.includes('--json');

  const localOnlyFlag = addFlags.includes('--local-only')
    ? '--local-only'
    : createFlags.includes('--local-only')
      ? '--local-only'
      : addSupportsNoPush || createSupportsNoPush
        ? '--no-push'
        : null;

  const cap: FtcCapabilities = {
    helpTextSha256,
    supportsNoPush: createSupportsNoPush || addSupportsNoPush,
    supportsAll,
    supportsJson,
    localOnlyFlag,
    switchFlagHints: switchFlags,
    createSupportsNoPush,
    addSupportsNoPush,
    switchSupportsNoPush,
    mergeSupportsContinue: mergeFlags.includes('--continue'),
    supportsLocalOnlyInAdd: localOnlyFlag !== null,
    optionFlagsByCommand: {
      wrapper: wrapperFlags,
      create: createFlags,
      add: addFlags,
      switch: switchFlags,
      merge: mergeFlags,
    },
    helpTexts: {
      wrapper: wrapperText,
      create: createText,
      add: addText,
      switch: switchText,
      merge: mergeText,
    },
    ftcBinRealpath: realpath,
    ftcBinMtimeMs: mtimeMs,
  };

  cache.set(key, cap);
  return { ...cap, cached: false };
}
