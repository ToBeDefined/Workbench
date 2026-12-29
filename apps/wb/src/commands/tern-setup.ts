import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { writeWrapperScript } from '@wb/acp-facade/wrapper';
import type { FlagSpec, WbCommand } from '../cli-kit.js';

const flags: Record<string, FlagSpec> = {
  print: { type: 'boolean', description: 'Print suggested custom agent JSON fragment without writing anything (default)' },
  apply: { type: 'boolean', description: 'Explicitly apply custom agent entries into TERN_CONFIG_DIR/settings.json (with 0600 backup + atomic write)' },
  dir: { type: 'string', description: 'Override Tern config directory (default: TERN_CONFIG_DIR or platform Tern config dir)', placeholder: '<dir>' },
  id: { type: 'string', description: 'Custom agent id to register (default: wb-omp)', default: 'wb-omp', placeholder: '<id>' },
  name: { type: 'string', description: 'Display name in Tern agent picker (default: Workbench omp (Facade))', placeholder: '<name>' },
  agent: { type: 'string', description: 'Agent profile label embedded in wrapper file name (default: omp)', default: 'omp' },
  'wrapper-dir': { type: 'string', description: 'Directory for wrapper scripts (default: <workbenchHome>/bin)', placeholder: '<dir>' },
  entry: { type: 'string', description: 'Absolute wb CLI entry script path used inside the wrapper', placeholder: '<path>' },
  'tern-bin': { type: 'string', description: 'Tern binary path for read-only doctor version check', placeholder: '<path>' },
};

interface CustomAgentEntry {
  id: string;
  name: string;
  command: string;
  args: string[];
  env?: Record<string, string>;
  [key: string]: unknown;
}

function strFlag(v: string | boolean | undefined): string | undefined {
  return typeof v === 'string' && v.length > 0 ? v : undefined;
}

function isPlainObject(v: unknown): v is Record<string, unknown> {
  return !!v && typeof v === 'object' && !Array.isArray(v);
}

function resolveTernConfigDir(flagDir: string | undefined, env: NodeJS.ProcessEnv): string {
  if (flagDir) return path.resolve(flagDir);
  const envDir = env.TERN_CONFIG_DIR ?? process.env.TERN_CONFIG_DIR;
  if (envDir && envDir.length > 0) return path.resolve(envDir);
  const home = env.HOME && env.HOME.length > 0 ? env.HOME : os.homedir();
  if (process.platform === 'darwin') return path.join(home, 'Library', 'Application Support', 'Tern');
  if (process.platform === 'win32') return path.join(env.APPDATA || path.join(home, 'AppData', 'Roaming'), 'Tern');
  return path.join(env.XDG_CONFIG_HOME || path.join(home, '.config'), 'tern');
}

function resolveDefaultWbEntry(): string {
  const tsEntry = path.resolve(import.meta.dirname, '..', 'bin.ts');
  if (fs.existsSync(tsEntry)) return tsEntry;
  return path.resolve(import.meta.dirname, '..', 'bin.js');
}

function validateAgentId(id: string): string {
  if (!/^[a-z][a-z0-9._-]{0,63}$/.test(id)) {
    throw new Error(`invalid custom agent id '${id}' (must match ^[a-z][a-z0-9._-]{0,63}$ and not collide with built-in agent ids)`);
  }
  const builtinIds = new Set(['omp', 'claude', 'codex', 'gemini', 'cursor', 'opencode', 'agy']);
  if (builtinIds.has(id)) {
    throw new Error(`custom agent id '${id}' collides with a built-in Tern agent id; choose e.g. 'wb-omp'`);
  }
  return id;
}

interface ResolvedPaths {
  configDir: string;
  settingsPath: string;
  wrapperDir: string;
  wrapperPath: string;
  agentId: string;
  agentName: string;
}

function computePaths(argsFlags: Record<string, string | boolean>, env: NodeJS.ProcessEnv, workbenchHome: string): ResolvedPaths {
  const configDir = resolveTernConfigDir(strFlag(argsFlags.dir), env);
  const settingsPath = path.join(configDir, 'settings.json');
  const agentId = validateAgentId(strFlag(argsFlags.id) ?? 'wb-omp');
  const agentName = strFlag(argsFlags.name) ?? 'Workbench omp (Facade)';
  const wrapperDir = path.resolve(strFlag(argsFlags['wrapper-dir']) ?? path.join(workbenchHome, 'bin'));
  const safeAgentTag = agentId.replace(/[^A-Za-z0-9._-]/g, '-');
  const wrapperPath = path.join(wrapperDir, `wb-acp-${safeAgentTag}`);
  return { configDir, settingsPath, wrapperDir, wrapperPath, agentId, agentName };
}

function buildCustomAgentEntry(p: ResolvedPaths): CustomAgentEntry {
  return {
    id: p.agentId,
    name: p.agentName,
    command: p.wrapperPath,
    args: [],
  };
}

function atomicWriteFile0600(targetPath: string, content: string | Buffer): void {
  const dir = path.dirname(targetPath);
  const tmp = path.join(dir, `.tmp-${path.basename(targetPath)}-${process.pid}-${Math.random().toString(36).slice(2, 8)}`);
  let fd: number | undefined;
  try {
    fd = fs.openSync(tmp, 'wx', 0o600);
    if (typeof content === 'string') fs.writeSync(fd, content, null, 'utf8');
    else fs.writeSync(fd, content, 0, content.byteLength);
    fs.fsyncSync(fd);
    fs.closeSync(fd);
    fd = undefined;
    fs.chmodSync(tmp, 0o600);
    fs.renameSync(tmp, targetPath);
    fs.chmodSync(targetPath, 0o600);
  } catch (err) {
    if (fd !== undefined) {
      try { fs.closeSync(fd); } catch {}
    }
    try { fs.rmSync(tmp, { force: true }); } catch {}
    throw err;
  }
}

function readSettingsForApply(settingsPath: string): { exists: boolean; raw: string | null; parsed: Record<string, unknown> } {
  if (!fs.existsSync(settingsPath)) return { exists: false, raw: null, parsed: {} };
  const raw = fs.readFileSync(settingsPath, 'utf8');
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw) as unknown;
  } catch {
    throw new Error(`settings.json at ${settingsPath} is not valid JSON; refusing to overwrite`);
  }
  if (!isPlainObject(parsed)) {
    throw new Error(`settings.json at ${settingsPath} root must be a JSON object; refusing to overwrite`);
  }
  if (parsed.agents !== undefined && !isPlainObject(parsed.agents)) {
    throw new Error(`settings.json agents field must be an object; refusing to overwrite`);
  }
  if (isPlainObject(parsed.agents) && parsed.agents.custom !== undefined) {
    const custom = parsed.agents.custom;
    if (!Array.isArray(custom) || !custom.every((item) => isPlainObject(item))) {
      throw new Error(`settings.json agents.custom must be an array of objects; refusing to overwrite`);
    }
  }
  return { exists: true, raw, parsed };
}

function isExecutableFile(p: string): boolean {
  try {
    const st = fs.statSync(p);
    if (!st.isFile()) return false;
    fs.accessSync(p, fs.constants.X_OK);
    return true;
  } catch {
    return false;
  }
}

function ternVersionCheck(ternBin: string, env: NodeJS.ProcessEnv, configDir: string): { ok: boolean; version: string | null; compatible: boolean; detail?: string } {
  try {
    const r = spawnSync(ternBin, ['--version'], {
      encoding: 'utf8',
      timeout: 5_000,
      shell: false,
      env: {
        PATH: env.PATH || process.env.PATH || '/usr/bin:/bin',
        HOME: env.HOME || process.env.HOME || os.homedir(),
        TERN_CONFIG_DIR: configDir,
      },
    });
    const out = `${r.stdout || ''} ${r.stderr || ''}`.trim();
    if (r.error || r.status !== 0) {
      return { ok: false, version: null, compatible: false, detail: r.error ? String(r.error.message || r.error) : `exit=${r.status} ${out.slice(0, 200)}` };
    }
    const m = /(\d+)\.(\d+)\.(\d+)/.exec(out);
    if (!m) return { ok: false, version: null, compatible: false, detail: `unrecognized version output: ${out.slice(0, 120)}` };
    const major = Number(m[1]);
    return { ok: true, version: m[0], compatible: major >= 1 };
  } catch (err) {
    return { ok: false, version: null, compatible: false, detail: err instanceof Error ? err.message : String(err) };
  }
}

export const command: WbCommand = {
  name: 'tern',
  summary: 'Manage Workbench Tern custom agent integration (setup --print/--apply, read-only doctor)',
  flags,
  examples: [
    'wb tern setup --print',
    'wb tern setup --apply',
    'wb tern doctor',
  ],
  async run(args, ctx): Promise<number> {
    const sub = args.positionals[0] ?? 'setup';
    if (sub !== 'setup' && sub !== 'doctor') {
      ctx.writeLog(`wb tern: unknown subcommand '${sub}' (expected: setup or doctor)`);
      if (ctx.json) ctx.writeJson({ ok: false, error: { message: `unknown subcommand '${sub}'` } });
      return 2;
    }

    let paths: ResolvedPaths;
    try {
      paths = computePaths(args.flags, ctx.env, ctx.workbenchHome);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      ctx.writeLog(`wb tern: ${msg}`);
      ctx.writeJson({ ok: false, error: { message: msg } });
      return 2;
    }

    if (sub === 'doctor') {
      // Strictly read-only: no directory creation, no wrapper write, no settings modification.
      let settingsExists = false;
      let customAgent: CustomAgentEntry | null = null;
      let settingsParseError: string | null = null;
      try {
        if (fs.existsSync(paths.settingsPath)) {
          settingsExists = true;
          const parsed = JSON.parse(fs.readFileSync(paths.settingsPath, 'utf8')) as unknown;
          const custom = isPlainObject(parsed) && isPlainObject(parsed.agents) && Array.isArray(parsed.agents.custom) ? parsed.agents.custom : [];
          const found = custom.find((item) => isPlainObject(item) && item.id === paths.agentId);
          if (isPlainObject(found)) customAgent = found as CustomAgentEntry;
        }
      } catch (err) {
        settingsParseError = err instanceof Error ? err.message : String(err);
      }

      const customAgentPresent = customAgent !== null;
      const targetWrapperPath = customAgent && typeof customAgent.command === 'string' && path.isAbsolute(customAgent.command)
        ? customAgent.command
        : paths.wrapperPath;
      const wrapperExists = (() => {
        try { return fs.existsSync(targetWrapperPath) && fs.statSync(targetWrapperPath).isFile(); } catch { return false; }
      })();
      const wrapperExecutable = isExecutableFile(targetWrapperPath);
      const commandMatches = customAgent !== null && customAgent.command === paths.wrapperPath;

      const ternBin = strFlag(args.flags['tern-bin']) ?? ctx.env.WB_TERN_BIN ?? '/Applications/Tern.app/Contents/MacOS/tern';
      const tv = ternVersionCheck(ternBin, ctx.env, paths.configDir);
      const ok =
        wrapperExists &&
        wrapperExecutable &&
        settingsExists &&
        customAgentPresent &&
        tv.compatible &&
        settingsParseError === null;

      const report = {
        ok,
        settingsPath: paths.settingsPath,
        wrapperPath: targetWrapperPath,
        expectedWrapperPath: paths.wrapperPath,
        agentId: paths.agentId,
        checks: {
          wrapperExists,
          wrapperExecutable,
          settingsExists,
          customAgentPresent,
          commandMatches,
          ternVersion: tv.version,
          ternCompatible: tv.compatible,
          ternVersionDetail: tv.detail ?? null,
          settingsParseError,
        },
      };
      ctx.writeJson(report);
      return ok ? 0 : 1;
    }

    const doApply = args.flags.apply === true || args.flags.apply === 'true';
    if (!doApply) {
      // Default / explicit --print: zero filesystem writes (no wrapper, no settings touch, no backup).
      const fragment = { agents: { custom: [buildCustomAgentEntry(paths)] } };
      ctx.writeJson(fragment);
      return 0;
    }

    try {
      // Validate settings schema BEFORE any mutation (including before wrapper write).
      const existing = readSettingsForApply(paths.settingsPath);

      const entryPathRaw = strFlag(args.flags.entry) ?? resolveDefaultWbEntry();
      const entryPath = path.resolve(entryPathRaw);
      if (!fs.existsSync(entryPath)) {
        throw new Error(`wrapper entry script does not exist: ${entryPath}`);
      }

      const written = writeWrapperScript({
        dir: paths.wrapperDir,
        fileName: path.basename(paths.wrapperPath),
        entryPath,
        subcommand: 'acp-facade',
      });

      const builtEntry = buildCustomAgentEntry(paths);
      const prevAgents = isPlainObject(existing.parsed.agents) ? existing.parsed.agents : {};
      const prevCustom = Array.isArray(prevAgents.custom) ? prevAgents.custom : [];

      const nextCustom: CustomAgentEntry[] = [];
      let replaced = false;
      for (const item of prevCustom) {
        const rec = isPlainObject(item) ? item : {};
        if (rec.id === builtEntry.id) {
          nextCustom.push({ ...(rec as CustomAgentEntry), ...builtEntry, args: builtEntry.args });
          replaced = true;
        } else {
          nextCustom.push(rec as CustomAgentEntry);
        }
      }
      if (!replaced) nextCustom.push(builtEntry);

      const nextSettings: Record<string, unknown> = {
        ...existing.parsed,
        agents: {
          ...prevAgents,
          custom: nextCustom,
        },
      };

      let backupPath: string | null = null;
      if (existing.exists && existing.raw !== null) {
        const stamp = new Date().toISOString().replace(/[^0-9A-Za-z]/g, '').slice(0, 14);
        let candidate = `${paths.settingsPath}.bak-${stamp}`;
        let n = 1;
        while (fs.existsSync(candidate)) {
          n += 1;
          candidate = `${paths.settingsPath}.bak-${stamp}-${n}`;
        }
        fs.writeFileSync(candidate, existing.raw, { encoding: 'utf8', mode: 0o600 });
        fs.chmodSync(candidate, 0o600);
        backupPath = candidate;
      }

      atomicWriteFile0600(paths.settingsPath, `${JSON.stringify(nextSettings, null, 2)}\n`);

      const result = {
        ok: true,
        applied: true,
        settingsPath: paths.settingsPath,
        backupPath,
        wrapperPath: written.wrapperPath,
        agent: builtEntry,
      };
      ctx.writeJson(result);
      return 0;
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      ctx.writeLog(`wb tern setup: ${msg}`);
      ctx.writeJson({ ok: false, applied: false, error: { message: msg } });
      return 1;
    }
  },
};
