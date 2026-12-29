import fs from 'node:fs';
import path from 'node:path';
import { spawnSync } from 'node:child_process';

export const DEFAULT_RUNNER_SERVICE_LABEL = 'so.workbench.runner';
const SAFE_STATIC_ENV_KEYS = new Set(['PATH', 'HOME', 'LANG', 'LC_ALL', 'USER', 'LOGNAME', 'TMPDIR']);
const SENSITIVE_ENV_KEY_RE = /TOKEN|SECRET|KEY|PASSWORD|CREDENTIAL|AUTH/i;

function xmlEscape(value: string): string {
  return String(value)
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&apos;');
}

export function filterSafePlistEnv(envAllowlist?: Record<string, string> | readonly string[]): Record<string, string> {
  const out: Record<string, string> = {};
  const entries: Array<[string, unknown]> = Array.isArray(envAllowlist)
    ? envAllowlist.map((k) => [k, process.env[k]])
    : Object.entries(envAllowlist ?? {});

  for (const [key, rawVal] of entries) {
    const allowedPrefix = key.startsWith('WB_RUNNER_');
    if (!SAFE_STATIC_ENV_KEYS.has(key) && !allowedPrefix) continue;
    if (SENSITIVE_ENV_KEY_RE.test(key)) continue;
    if (rawVal === undefined || rawVal === null) continue;
    out[key] = String(rawVal);
  }
  return out;
}

export interface LaunchAgentPlistInput {
  label?: string | undefined;
  programArgs: string[];
  workingDirectory?: string | undefined;
  stdoutPath?: string | undefined;
  stderrPath?: string | undefined;
  envAllowlist?: Record<string, string> | readonly string[] | undefined;
  runAtLoad?: boolean | undefined;
}

export function renderLaunchAgentPlist(input: LaunchAgentPlistInput): string {
  if (!Array.isArray(input.programArgs) || input.programArgs.length === 0) {
    throw new Error('renderLaunchAgentPlist requires non-empty programArgs array');
  }
  const label = input.label ?? DEFAULT_RUNNER_SERVICE_LABEL;
  const lines: string[] = [
    '<?xml version="1.0" encoding="UTF-8"?>',
    '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">',
    '<plist version="1.0">',
    '<dict>',
    '  <key>Label</key>',
    `  <string>${xmlEscape(label)}</string>`,
    '  <key>ProgramArguments</key>',
    '  <array>',
    ...input.programArgs.map((a) => `    <string>${xmlEscape(a)}</string>`),
    '  </array>',
    `  <key>RunAtLoad</key>`,
    `  <${input.runAtLoad === false ? 'false' : 'true'}/>`,
  ];

  if (input.workingDirectory) {
    lines.push('  <key>WorkingDirectory</key>', `  <string>${xmlEscape(input.workingDirectory)}</string>`);
  }
  if (input.stdoutPath) {
    lines.push('  <key>StandardOutPath</key>', `  <string>${xmlEscape(input.stdoutPath)}</string>`);
  }
  if (input.stderrPath) {
    lines.push('  <key>StandardErrorPath</key>', `  <string>${xmlEscape(input.stderrPath)}</string>`);
  }

  const env = filterSafePlistEnv(input.envAllowlist);
  const envKeys = Object.keys(env).sort();
  if (envKeys.length > 0) {
    lines.push('  <key>EnvironmentVariables</key>', '  <dict>');
    for (const k of envKeys) {
      lines.push(`    <key>${xmlEscape(k)}</key>`, `    <string>${xmlEscape(env[k])}</string>`);
    }
    lines.push('  </dict>');
  }

  lines.push('</dict>', '</plist>', '');
  return lines.join('\n');
}

function quoteSystemdArg(arg: string): string {
  if (/^[A-Za-z0-9_@%+=:,./-]+$/.test(arg)) return arg;
  return `"${arg.replace(/\\/g, '\\\\').replace(/"/g, '\\"')}"`;
}

export interface SystemdUserUnitInput {
  description?: string | undefined;
  execStart: string | string[];
  workingDirectory?: string | undefined;
  environmentFile?: string | undefined;
  restartSec?: number | undefined;
}

export function renderSystemdUserUnit(input: SystemdUserUnitInput): string {
  const execLine = Array.isArray(input.execStart)
    ? input.execStart.map(quoteSystemdArg).join(' ')
    : String(input.execStart);
  if (!execLine.trim()) throw new Error('renderSystemdUserUnit requires non-empty execStart');

  const lines = [
    '[Unit]',
    `Description=${(input.description ?? 'Workbench Remote Runner').replace(/[\r\n]/g, ' ')}`,
    'After=network-online.target',
    '',
    '[Service]',
    'Type=simple',
    `ExecStart=${execLine}`,
    ...(input.workingDirectory ? [`WorkingDirectory=${input.workingDirectory}`] : []),
    ...(input.environmentFile ? [`EnvironmentFile=${input.environmentFile}`] : []),
    'Restart=on-failure',
    `RestartSec=${input.restartSec ?? 5}`,
    'KillSignal=SIGTERM',
    'TimeoutStopSec=45',
    '',
    '[Install]',
    'WantedBy=default.target',
    '',
  ];
  return lines.join('\n');
}

export interface ServicePlanFile {
  path: string;
  relativePath: string;
  kind: 'launchd-plist' | 'systemd-unit';
  content: string;
  mode: number;
}

export interface ServiceManagerOptions {
  platform?: string | undefined;
  label?: string | undefined;
  programArgs?: string[] | undefined;
  workingDirectory?: string | undefined;
  stdoutPath?: string | undefined;
  stderrPath?: string | undefined;
  envAllowlist?: Record<string, string> | readonly string[] | undefined;
  runAtLoad?: boolean | undefined;
  description?: string | undefined;
  restartSec?: number | undefined;
}

export interface InstallResult {
  ok: boolean;
  dryRun: boolean;
  applied: boolean;
  targetDir: string;
  files: string[];
  commandsExecuted: Array<{ bin: string; args: string[] }>;
}

const FORBIDDEN_SYSTEM_PREFIXES = ['/Library', '/etc', '/usr', '/bin', '/sbin', '/System'];

function assertSafeTargetDir(targetDir: string): string {
  if (!targetDir || typeof targetDir !== 'string') throw new Error('install/renderPlan requires an explicit targetDir');
  const abs = path.resolve(targetDir);
  for (const bad of FORBIDDEN_SYSTEM_PREFIXES) {
    if (abs === bad || abs.startsWith(bad + path.sep)) {
      throw new Error(`refusing to write runner service into system directory: ${abs}`);
    }
  }
  return abs;
}

export class ServiceManager {
  readonly options: ServiceManagerOptions;

  constructor(options: ServiceManagerOptions = {}) {
    this.options = options;
  }

  private resolvedProgramArgs(targetDir: string): string[] {
    if (this.options.programArgs && this.options.programArgs.length > 0) return this.options.programArgs;
    return [process.execPath, path.join(targetDir, 'workbench-runner-dist', 'main.js')];
  }

  renderPlan(targetDir: string): ServicePlanFile[] & { files?: ServicePlanFile[]; actions?: string[] } {
    const abs = path.resolve(targetDir);
    const platform = this.options.platform ?? process.platform;
    const label = this.options.label ?? DEFAULT_RUNNER_SERVICE_LABEL;
    const programArgs = this.resolvedProgramArgs(abs);
    const stdoutPath = this.options.stdoutPath ?? path.join(abs, 'logs', 'stdout.log');
    const stderrPath = this.options.stderrPath ?? path.join(abs, 'logs', 'stderr.log');

    let file: ServicePlanFile;
    if (platform === 'darwin') {
      file = {
        path: path.join(abs, `${label}.plist`),
        relativePath: `${label}.plist`,
        kind: 'launchd-plist',
        content: renderLaunchAgentPlist({
          label,
          programArgs,
          workingDirectory: this.options.workingDirectory ?? abs,
          stdoutPath,
          stderrPath,
          ...(this.options.envAllowlist !== undefined ? { envAllowlist: this.options.envAllowlist } : {}),
          runAtLoad: this.options.runAtLoad ?? true,
        }),
        mode: 0o644,
      };
    } else {
      file = {
        path: path.join(abs, `${label}.service`),
        relativePath: `${label}.service`,
        kind: 'systemd-unit',
        content: renderSystemdUserUnit({
          description: this.options.description ?? 'Workbench Remote Runner',
          execStart: programArgs,
          workingDirectory: this.options.workingDirectory ?? abs,
          environmentFile: path.join(abs, 'runner.env'),
          restartSec: this.options.restartSec ?? 5,
        }),
        mode: 0o644,
      };
    }
    const arr = [file] as ServicePlanFile[] & { files?: ServicePlanFile[]; actions?: string[] };
    Object.defineProperty(arr, 'files', { value: arr, enumerable: false });
    Object.defineProperty(arr, 'actions', { value: [`write:${file.relativePath}`], enumerable: false });
    return arr;
  }

  install(input: { targetDir: string; dryRun?: boolean; apply?: boolean }): InstallResult {
    const abs = assertSafeTargetDir(input.targetDir);
    const plan = this.renderPlan(abs);
    fs.mkdirSync(abs, { recursive: true, mode: 0o755 });
    const written: string[] = [];
    for (const f of plan) {
      const dest = path.join(abs, f.relativePath);
      fs.writeFileSync(dest, f.content, { mode: f.mode });
      written.push(dest);
    }

    const shouldApply = input.apply === true && input.dryRun !== true;
    const commandsExecuted: Array<{ bin: string; args: string[] }> = [];

    if (shouldApply) {
      const platform = this.options.platform ?? process.platform;
      if (platform === 'darwin') {
        const uid = typeof process.getuid === 'function' ? process.getuid() : 0;
        const args = ['bootstrap', `gui/${uid}`, written[0]];
        spawnSync('launchctl', args, { stdio: 'pipe' });
        commandsExecuted.push({ bin: 'launchctl', args });
      } else if (platform === 'linux') {
        const args1 = ['--user', 'daemon-reload'];
        spawnSync('systemctl', args1, { stdio: 'pipe' });
        commandsExecuted.push({ bin: 'systemctl', args: args1 });
        const args2 = ['--user', 'enable', '--now', path.basename(written[0])];
        spawnSync('systemctl', args2, { stdio: 'pipe' });
        commandsExecuted.push({ bin: 'systemctl', args: args2 });
      }
    }

    return {
      ok: true,
      dryRun: !shouldApply,
      applied: shouldApply,
      targetDir: abs,
      files: written,
      commandsExecuted,
    };
  }
}
