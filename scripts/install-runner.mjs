#!/usr/bin/env node
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {
  ServiceManager,
  renderLaunchAgentPlist,
} from '../packages/runner-remote/src/service-manager.ts';

export function parseInstallRunnerArgs(argv = process.argv.slice(2)) {
  let dryRun = false;
  let apply = false;
  let outDir = null;
  let platform = process.platform;
  let label = 'so.workbench.runner';

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--dry-run') dryRun = true;
    else if (arg === '--apply') apply = true;
    else if (arg === '--out') {
      outDir = argv[i + 1];
      if (!outDir) throw new Error('--out requires a directory path');
      i += 1;
    } else if (arg === '--platform') {
      platform = argv[i + 1];
      if (platform !== 'darwin' && platform !== 'linux') throw new Error(`--platform must be darwin or linux, got ${platform}`);
      i += 1;
    } else if (arg === '--label') {
      label = argv[i + 1];
      i += 1;
    } else if (arg === '--self-test') {
      return { selfTest: true, dryRun, apply, outDir, platform, label };
    } else if (arg === '--help' || arg === '-h') {
      return { help: true, dryRun, apply, outDir, platform, label };
    } else {
      throw new Error(`unknown argument: ${arg}`);
    }
  }
  return { dryRun, apply, outDir, platform, label };
}

export function runInstallRunnerCli(argv = process.argv.slice(2)) {
  const opts = parseInstallRunnerArgs(argv);
  if (opts.help) {
    return { code: 0, output: 'Usage: install-runner.mjs --dry-run --out <dir> [--platform darwin|linux] [--apply]\n' };
  }
  if (opts.selfTest) {
    const p = renderLaunchAgentPlist({ programArgs: ['/bin/echo', 'a b & c'], envAllowlist: { PATH: '/usr/bin', WB_RUNNER_TOKEN: 'secret' } });
    const ok = p.includes('a b &amp; c') && !p.includes('secret');
    return { code: ok ? 0 : 1, output: JSON.stringify({ selfTest: ok }) + '\n' };
  }
  if (opts.apply && opts.dryRun) {
    throw new Error('refusing --apply combined with --dry-run');
  }

  const outDir = path.resolve(opts.outDir ?? fs.mkdtempSync(path.join(os.tmpdir(), 'wb-runner-service-plan-')));
  const mgr = new ServiceManager({
    platform: opts.platform,
    label: opts.label,
    programArgs: [process.execPath, path.resolve('apps/workbench-runner/dist/main.js'), '--state-dir', path.join(outDir, 'state')],
    workingDirectory: outDir,
  });
  const res = mgr.install({ targetDir: outDir, dryRun: opts.dryRun || !opts.apply, apply: opts.apply && !opts.dryRun });
  const summary = {
    ok: true,
    platform: opts.platform,
    dryRun: res.dryRun,
    applied: res.applied,
    outDir,
    files: res.files,
    actions: res.files.map((f) => `wrote ${f}`),
    note: opts.dryRun ? 'dry-run: service files written to outDir only; no service manager commands executed' : undefined,
  };
  return { code: 0, result: summary, output: `${JSON.stringify(summary, null, 2)}\n` };
}

const isMain = process.argv[1] && path.resolve(process.argv[1]) === path.resolve(new URL(import.meta.url).pathname);
if (isMain) {
  try {
    const r = runInstallRunnerCli();
    if (r.output) process.stdout.write(r.output);
    if (r.code) process.exitCode = r.code;
  } catch (err) {
    process.stderr.write(`install-runner error: ${err instanceof Error ? err.message : String(err)}\n`);
    process.exitCode = 2;
  }
}
