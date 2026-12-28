import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { DatabaseSync } from 'node:sqlite';
import type { FlagSpec, WbCommand } from '../cli-kit.js';

const flags: Record<string, FlagSpec> = {
  spawn: {
    type: 'boolean',
    description: 'Auto-start workbenchd via daemon-launch if socket is not reachable (default: passive, no spawn)',
  },
};

function findOnPath(exe: string, pathEnv: string): string | undefined {
  for (const dir of pathEnv.split(path.delimiter).filter(Boolean)) {
    const p = path.join(dir, exe);
    try {
      fs.accessSync(p, fs.constants.X_OK);
      if (fs.statSync(p).isFile()) return p;
    } catch {}
  }
  return undefined;
}

function isExecutableFile(p: string): boolean {
  try {
    fs.accessSync(p, fs.constants.X_OK);
    return fs.statSync(p).isFile();
  } catch {
    return false;
  }
}

function runVersion(cmd: string, env: NodeJS.ProcessEnv): { ok: boolean; raw: string } {
  try {
    const out = execFileSync(cmd, ['--version'], {
      timeout: 5_000,
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'pipe'],
      env: {
        PATH: env.PATH || process.env.PATH || '/usr/bin:/bin',
        HOME: env.HOME || os.homedir(),
      },
    });
    return { ok: true, raw: String(out).trim() };
  } catch (err) {
    return { ok: false, raw: (err as Error).message };
  }
}

export const command: WbCommand = {
  name: 'doctor',
  summary: 'Run passive local and daemon health checks (never starts a model session)',
  flags,
  examples: [
    'wb doctor --json',
    'wb doctor --json --spawn',
  ],
  async run(args, ctx): Promise<number> {
    const env = ctx.env;
    const pathEnv = String(args.flags.path || env.PATH || process.env.PATH || '');

    const nodeMajor = Number(process.versions.node.split('.')[0] || 0);
    const nodeInfo = { ok: nodeMajor >= 24, version: process.version, execPath: process.execPath };

    let sqliteInfo: Record<string, unknown>;
    try {
      const mem = new DatabaseSync(':memory:');
      mem.exec('CREATE VIRTUAL TABLE temp.wb_doctor_probe USING fts5(content)');
      mem.exec('DROP TABLE temp.wb_doctor_probe');
      const ver = (mem.prepare('SELECT sqlite_version() AS v').get() as { v: string }).v;
      mem.close();
      sqliteInfo = { ok: true, fts5: true, version: ver };
    } catch (err) {
      sqliteInfo = { ok: false, fts5: false, error: (err as Error).message };
    }

    const ompFlag = typeof args.flags.omp === 'string' ? args.flags.omp : undefined;
    const candidates = [
      ompFlag,
      ctx.ompBinaryPath,
      env.WB_OMP_BINARY,
      path.join(os.homedir(), 'Library', 'Application Support', 'Tern', 'omp', 'bin', 'omp'),
    ].filter((v): v is string => typeof v === 'string' && v.length > 0);

    let ompPath: string | undefined;
    for (const c of candidates) {
      if (c.includes('/') || c.includes('\\')) {
        if (isExecutableFile(c)) { ompPath = c; break; }
      } else {
        const found = findOnPath(c, pathEnv);
        if (found) { ompPath = found; break; }
      }
    }
    if (!ompPath) ompPath = findOnPath('omp', pathEnv);

    let ompInfo: Record<string, unknown>;
    if (ompPath) {
      const v = runVersion(ompPath, env);
      ompInfo = {
        ok: v.ok,
        path: ompPath,
        version: v.ok ? v.raw.split('\n')[0]!.replace(/^omp\//, '') : undefined,
        rawVersion: v.ok ? v.raw.split('\n')[0] : undefined,
        error: v.ok ? undefined : v.raw,
        paidModelProbed: false,
      };
    } else {
      ompInfo = { ok: false, error: 'omp binary not found (set WB_OMP_BINARY or --omp)', paidModelProbed: false };
    }

    const gitExec = findOnPath('git', pathEnv) ?? 'git';
    const gitRun = runVersion(gitExec, env);
    const gitInfo = { ok: gitRun.ok, version: gitRun.raw.split('\n')[0], path: findOnPath('git', pathEnv) };

    const tools: Record<string, { present: boolean; path?: string }> = {};
    for (const t of ['xcodebuild', 'adb', 'baguette']) {
      const found = findOnPath(t, pathEnv);
      tools[t] = found ? { present: true, path: found } : { present: false };
    }

    let daemonInfo: Record<string, unknown>;
    try {
      const health = await ctx.client.request<Record<string, unknown>>('system.health', {}, { timeoutMs: 1_000 });
      const metrics = await ctx.client.request<Record<string, unknown>>('system.metrics', {}, { timeoutMs: 2_000 }).catch(() => null);
      daemonInfo = { reachable: true, socketPath: ctx.socketPath, health, metrics };
    } catch (err) {
      daemonInfo = {
        reachable: false,
        socketPath: ctx.socketPath,
        message: err instanceof Error ? err.message : String(err),
      };
    }

    let homeMode: string | undefined;
    try {
      homeMode = '0' + (fs.statSync(ctx.workbenchHome).mode & 0o777).toString(8);
    } catch {}

    const ok = Boolean(nodeInfo.ok) && sqliteInfo.ok === true && ompInfo.ok === true && gitInfo.ok === true;
    const report = {
      ok,
      checkedAt: Date.now(),
      pid: process.pid,
      node: nodeInfo,
      sqlite: sqliteInfo,
      omp: ompInfo,
      git: gitInfo,
      tools,
      workbenchHome: ctx.workbenchHome,
      workbenchHomeMode: homeMode ?? null,
      daemon: daemonInfo,
    };

    if (ctx.json) {
      ctx.writeJson(report);
    } else {
      ctx.writeHuman(`doctor: ${report.ok ? 'OK' : 'ISSUES FOUND'}`);
      ctx.writeHuman(`  node: ${nodeInfo.version} (${nodeInfo.ok ? 'ok' : 'need >=24'})`);
      ctx.writeHuman(`  sqlite/fts5: ${sqliteInfo.ok ? 'ok' : 'failed'} (${String(sqliteInfo.version ?? '')})`);
      ctx.writeHuman(`  omp: ${ompInfo.ok ? `${String(ompInfo.version)} at ${String(ompPath)}` : 'not ok'}`);
      ctx.writeHuman(`  git: ${gitInfo.ok ? String(gitInfo.version) : 'not found'}`);
      ctx.writeHuman(`  daemon: ${daemonInfo.reachable ? `reachable at ${ctx.socketPath}` : `not reachable at ${ctx.socketPath} (pass --spawn to start)`}`);
    }
    return report.ok ? 0 : 3;
  },
};
