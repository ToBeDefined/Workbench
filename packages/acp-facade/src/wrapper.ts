import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

export function escapeShellSingleQuote(value: string): string {
  return `'${String(value).replace(/'/g, `'\\''`)}'`;
}

export interface BuildWrapperScriptOptions {
  nodePath?: string;
  entryPath: string;
  subcommand?: string;
}

export function buildWrapperScript(options: BuildWrapperScriptOptions): string {
  const nodePath = options.nodePath ?? process.execPath;
  if (!path.isAbsolute(nodePath)) {
    throw new Error(`Wrapper nodePath must be an absolute path (no PATH lookup needed): ${nodePath}`);
  }
  if (!options.entryPath || !path.isAbsolute(options.entryPath)) {
    throw new Error(`Wrapper entryPath must be an absolute path: ${options.entryPath}`);
  }
  const sub = options.subcommand ?? 'acp-facade';
  if (!/^[a-zA-Z0-9_-]+$/.test(sub)) {
    throw new Error(`Invalid wrapper subcommand token: ${sub}`);
  }
  return `#!/bin/sh\nexec ${escapeShellSingleQuote(nodePath)} ${escapeShellSingleQuote(options.entryPath)} ${sub} "$@"\n`;
}

export function defaultWrapperDir(env: NodeJS.ProcessEnv = process.env): string {
  const homeOverride = env.WORKBENCH_HOME;
  const base = homeOverride && homeOverride.length > 0 ? homeOverride : path.join(os.homedir(), '.workbench');
  return path.join(base, 'bin');
}

export interface WriteWrapperScriptOptions extends BuildWrapperScriptOptions {
  dir?: string;
  profile?: string;
  fileName?: string;
}

export interface WrittenWrapperScript {
  wrapperPath: string;
  content: string;
  command: string;
  args: string[];
  mode: number;
}

export function writeWrapperScript(options: WriteWrapperScriptOptions): WrittenWrapperScript {
  const dir = options.dir ? path.resolve(options.dir) : defaultWrapperDir();
  fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
  const dirMode = fs.statSync(dir).mode & 0o777;
  if (dirMode !== 0o700 && (options.dir !== undefined || dir.startsWith(path.resolve(os.homedir())) === false || dir.includes('.workbench'))) {
    fs.chmodSync(dir, 0o700);
  }

  const rawName = options.fileName ?? `wb-acp-${(options.profile ?? 'default').replace(/[^A-Za-z0-9._-]/g, '-')}`;
  if (!rawName || rawName.includes('/') || rawName.includes('\\') || rawName.includes('\0') || rawName === '.' || rawName === '..') {
    throw new Error(`Invalid wrapper fileName: ${rawName}`);
  }

  const wrapperPath = path.join(dir, rawName);
  const content = buildWrapperScript({
    ...(options.nodePath !== undefined ? { nodePath: options.nodePath } : {}),
    entryPath: options.entryPath,
    ...(options.subcommand !== undefined ? { subcommand: options.subcommand } : {}),
  });

  const tmp = path.join(dir, `.tmp-wrapper-${process.pid}-${Math.random().toString(36).slice(2, 8)}`);
  let fd: number | undefined;
  try {
    fd = fs.openSync(tmp, 'wx', 0o700);
    fs.writeSync(fd, content, null, 'utf8');
    fs.fsyncSync(fd);
    fs.closeSync(fd);
    fd = undefined;
    fs.chmodSync(tmp, 0o700);
    fs.renameSync(tmp, wrapperPath);
    fs.chmodSync(wrapperPath, 0o700);
  } catch (err) {
    if (fd !== undefined) {
      try { fs.closeSync(fd); } catch { /* ignore */ }
    }
    try { fs.rmSync(tmp, { force: true }); } catch { /* ignore */ }
    throw err;
  }

  const mode = fs.statSync(wrapperPath).mode & 0o777;
  return {
    wrapperPath,
    content,
    command: wrapperPath,
    args: [],
    mode,
  };
}

export function buildWrapperCustomAgentConfig(opts: { wrapperPath: string; args?: string[] }): { command: string; args: string[] } {
  return { command: opts.wrapperPath, args: [...(opts.args ?? [])] };
}
