import { spawn } from 'node:child_process';
import crypto from 'node:crypto';
import os from 'node:os';
import path from 'node:path';

export interface RunnerCapabilityMap {
  simctl: boolean;
  baguette: boolean;
  gradle: boolean;
  maestro: boolean;
  omp: boolean;
  [key: string]: boolean;
}

export interface RunnerLabels {
  os: NodeJS.Platform;
  arch: string;
  hostname: string;
  tags: string[];
  platforms: string[];
  capabilities: RunnerCapabilityMap;
  maxConcurrentJobs: number;
  projectKeys: string[];
  gitVersion: string;
  [key: string]: unknown;
}

export interface CollectRunnerLabelsOptions {
  overrides?: Record<string, unknown> | ReadonlyArray<string> | undefined;
  probe?: ((command: string, args: string[], timeoutMs?: number) => Promise<boolean>) | undefined;
  maxConcurrentJobs?: number | undefined;
  projectKeys?: string[] | undefined;
  allowedProjectRoots?: string[] | undefined;
}

export function probeExecutable(command: string, args: string[] = ['--version'], timeoutMs = 3000): Promise<boolean> {
  return new Promise((resolve) => {
    let settled = false;
    let child;
    try {
      child = spawn(command, args, { stdio: 'ignore', shell: false });
    } catch {
      resolve(false);
      return;
    }
    const finish = (ok: boolean) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      resolve(ok);
    };
    const timer = setTimeout(() => {
      try { child.kill('SIGKILL'); } catch { /* ignore */ }
      finish(false);
    }, timeoutMs);
    timer.unref?.();
    child.on('error', () => finish(false));
    child.on('close', (code) => finish(code === 0));
  });
}

function probeGitVersion(timeoutMs = 3000): Promise<string> {
  return new Promise((resolve) => {
    let child;
    try {
      child = spawn('git', ['--version'], { stdio: ['ignore', 'pipe', 'ignore'], shell: false });
    } catch {
      resolve('unknown');
      return;
    }
    let out = '';
    const timer = setTimeout(() => {
      try { child.kill('SIGKILL'); } catch { /* ignore */ }
      resolve('unknown');
    }, timeoutMs);
    timer.unref?.();
    child.stdout.on('data', (c: Buffer) => { out += c.toString('utf8'); });
    child.on('error', () => { clearTimeout(timer); resolve('unknown'); });
    child.on('close', (code) => {
      clearTimeout(timer);
      resolve(code === 0 && out.trim() ? out.trim() : 'unknown');
    });
  });
}

function parseOverrides(input: CollectRunnerLabelsOptions['overrides']): Record<string, unknown> {
  if (!input) return {};
  if (Array.isArray(input)) {
    const out: Record<string, unknown> = {};
    for (const item of input) {
      const eq = item.indexOf('=');
      if (eq > 0) out[item.slice(0, eq)] = item.slice(eq + 1);
    }
    return out;
  }
  return { ...(input as Record<string, unknown>) };
}

export async function collectRunnerLabels(options: CollectRunnerLabelsOptions = {}): Promise<RunnerLabels> {
  const probe = options.probe ?? ((cmd: string, args: string[], timeoutMs?: number) => probeExecutable(cmd, args, timeoutMs ?? 3000));
  const ov = parseOverrides(options.overrides);
  const capOverrides = (ov.capabilities && typeof ov.capabilities === 'object' ? ov.capabilities : {}) as Record<string, unknown>;

  const capBool = (name: keyof RunnerCapabilityMap, detected: boolean): boolean => {
    const direct = ov[name];
    const nested = capOverrides[name];
    if (typeof direct === 'boolean') return direct;
    if (typeof direct === 'string' && (direct === 'true' || direct === 'false')) return direct === 'true';
    if (typeof nested === 'boolean') return nested;
    if (typeof nested === 'string') return nested === 'true';
    return detected;
  };

  const [simctlDet, baguetteDet, gradleDet, maestroDet, ompDet, gitVersion] = await Promise.all([
    process.platform === 'darwin' ? probe('xcrun', ['simctl', 'help'], 3000) : Promise.resolve(false),
    probe('baguette', ['--version'], 3000),
    probe('gradle', ['--version'], 3000),
    probe('maestro', ['--version'], 3000),
    probe('omp', ['--version'], 3000),
    probeGitVersion(3000),
  ]);

  const capabilities: RunnerCapabilityMap = {
    simctl: capBool('simctl', simctlDet),
    baguette: capBool('baguette', baguetteDet),
    gradle: capBool('gradle', gradleDet),
    maestro: capBool('maestro', maestroDet),
    omp: capBool('omp', ompDet),
  };

  const platforms: string[] = [];
  if (capabilities.simctl) platforms.push('ios');
  if (capabilities.gradle || capabilities.maestro) platforms.push('android');

  const tags: string[] = [];
  const rawTags = ov.tags ?? options.overrides;
  if (Array.isArray(rawTags)) {
    for (const t of rawTags) {
      if (typeof t === 'string' && !t.includes('=') && t.length > 0 && !tags.includes(t)) tags.push(t);
    }
  } else if (typeof rawTags === 'string') {
    for (const t of rawTags.split(',').map((s) => s.trim()).filter(Boolean)) if (!tags.includes(t)) tags.push(t);
  }

  for (const [k, v] of Object.entries(ov)) {
    if (['tags', 'capabilities', 'os', 'arch', 'hostname', 'platforms', 'maxConcurrentJobs', 'projectKeys', 'gitVersion'].includes(k)) continue;
    if (typeof v === 'string' && !['simctl', 'baguette', 'gradle', 'maestro', 'omp'].includes(k)) {
      tags.push(`${k}=${v}`);
    }
  }

  const hostnameHash = crypto.createHash('sha256').update(os.hostname()).digest('hex').slice(0, 12);
  const maxConcurrentJobs = typeof ov.maxConcurrentJobs === 'number'
    ? ov.maxConcurrentJobs
    : typeof ov.maxConcurrentJobs === 'string'
      ? Number(ov.maxConcurrentJobs)
      : (options.maxConcurrentJobs ?? Math.max(1, Math.min(4, os.cpus().length)));

  const projectKeys = Array.isArray(ov.projectKeys)
    ? (ov.projectKeys as string[]).map(String)
    : options.projectKeys ?? (options.allowedProjectRoots ?? []).map((r) => path.basename(path.resolve(r)));

  const base: RunnerLabels = {
    os: process.platform,
    arch: process.arch,
    hostname: `sha256:${hostnameHash}`,
    tags,
    platforms,
    capabilities,
    maxConcurrentJobs: Number.isFinite(maxConcurrentJobs) && maxConcurrentJobs > 0 ? maxConcurrentJobs : 1,
    projectKeys,
    gitVersion: typeof ov.gitVersion === 'string' ? ov.gitVersion : gitVersion,
  };

  for (const key of ['os', 'arch', 'hostname', 'platforms'] as const) {
    if (ov[key] !== undefined) {
      if (key === 'platforms' && typeof ov.platforms === 'string') {
        base.platforms = ov.platforms.split(',').map((s) => s.trim()).filter(Boolean);
      } else {
        (base as Record<string, unknown>)[key] = ov[key];
      }
    }
  }
  return base;
}
