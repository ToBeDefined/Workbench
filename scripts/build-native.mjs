#!/usr/bin/env node
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const REPO_ROOT = fileURLToPath(new URL('..', import.meta.url));

export function resolveCargoEnv(extraEnv = {}) {
  const cargoBinDir = path.join(os.homedir(), '.cargo', 'bin');
  const currentPath = extraEnv.PATH ?? process.env.PATH ?? '';
  const pathEntries = currentPath.split(path.delimiter).filter(Boolean);
  const mergedPath = pathEntries.includes(cargoBinDir) ? currentPath : `${cargoBinDir}${path.delimiter}${currentPath}`;
  return {
    ...process.env,
    ...extraEnv,
    PATH: mergedPath,
  };
}

export function defaultTargetDir(env = process.env) {
  return env.CARGO_TARGET_DIR
    ? path.resolve(env.CARGO_TARGET_DIR)
    : path.join(REPO_ROOT, '.workbench-local', 'native-target');
}

export function locateNativeBinary(opts = {}) {
  const pkg = opts.packageName ?? 'wb-native-worker';
  const binName = opts.binName ?? pkg;
  const profile = opts.release ? 'release' : 'debug';
  const targetDir = opts.targetDir ?? defaultTargetDir();
  const exeName = process.platform === 'win32' ? `${binName}.exe` : binName;
  return path.join(targetDir, profile, exeName);
}

export function cargoMetadata(manifestPath, env) {
  const res = spawnSync('cargo', ['metadata', '--format-version', '1', '--no-deps', '--manifest-path', manifestPath], {
    encoding: 'utf8',
    env,
    maxBuffer: 64 * 1024 * 1024,
  });
  if (res.status !== 0) {
    throw new Error(`cargo metadata failed (${res.status}): ${res.stderr || res.stdout}`);
  }
  return JSON.parse(res.stdout);
}

export function buildNative(opts = {}) {
  const manifestPath = opts.manifestPath ?? path.join(REPO_ROOT, 'native', 'Cargo.toml');
  const pkg = opts.packageName ?? 'wb-native-worker';
  const release = Boolean(opts.release);
  const offline = Boolean(opts.offline);
  const env = resolveCargoEnv({ ...opts.env });

  if (!env.CARGO_TARGET_DIR) {
    env.CARGO_TARGET_DIR = opts.targetDir ?? path.join(REPO_ROOT, '.workbench-local', 'native-target');
  }
  fs.mkdirSync(env.CARGO_TARGET_DIR, { recursive: true });

  const args = ['build', '--manifest-path', manifestPath, '-p', pkg];
  if (release) args.push('--release');
  if (offline) args.push('--offline');
  if (opts.extraArgs?.length) args.push(...opts.extraArgs);

  const buildRes = spawnSync('cargo', args, { stdio: 'inherit', env });
  if (buildRes.status !== 0) {
    throw new Error(`cargo build failed with exit code ${buildRes.status}`);
  }

  const meta = cargoMetadata(manifestPath, env);
  const targetDirectory = meta.target_directory;
  const profileDir = release ? 'release' : 'debug';
  const binName = opts.binName ?? pkg;
  const exeName = process.platform === 'win32' ? `${binName}.exe` : binName;
  const binaryPath = path.join(targetDirectory, profileDir, exeName);

  if (!fs.existsSync(binaryPath)) {
    throw new Error(`Expected native binary not found after build: ${binaryPath}`);
  }
  return {
    ok: true,
    binaryPath,
    profile: profileDir,
    targetDir: targetDirectory,
    manifestPath,
    packageName: pkg,
  };
}

function parseCliArgs(argv) {
  const out = { release: false, offline: false, extraArgs: [] };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === '--release') out.release = true;
    else if (a === '--debug') out.release = false;
    else if (a === '--offline') out.offline = true;
    else if (a === '--package' || a === '-p') out.packageName = argv[++i];
    else if (a === '--bin') out.binName = argv[++i];
    else if (a === '--manifest-path') out.manifestPath = argv[++i];
    else if (a === '--target-dir') out.targetDir = argv[++i];
    else if (a === '--') {
      out.extraArgs = argv.slice(i + 1);
      break;
    }
  }
  return out;
}

const invokedAsScript = process.argv[1] && path.resolve(process.argv[1]) === path.resolve(fileURLToPath(import.meta.url));
if (invokedAsScript) {
  try {
    const result = buildNative(parseCliArgs(process.argv.slice(2)));
    console.log(JSON.stringify(result));
  } catch (err) {
    console.error(err instanceof Error ? err.message : String(err));
    process.exit(1);
  }
}
