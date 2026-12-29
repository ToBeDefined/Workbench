import crypto from 'node:crypto';
import { execFile } from 'node:child_process';
import { DeviceTargetSchema, DeviceTargetStateSchema } from '@wb/contracts/devices';
import type { DeviceTarget, DevicePlatform, DeviceKind, DeviceTargetState } from '@wb/contracts/devices';
import { computeDeviceCapabilities } from './capabilities.js';
import { DeviceRepo } from './device-repo.js';
import type { DatabaseSync } from 'node:sqlite';

export type InventoryExecFn = (
  argv: string[],
  opts?: { timeoutMs?: number },
) => Promise<{ exitCode: number; stdout: string; stderr: string }> | { exitCode: number; stdout: string; stderr: string };

export interface InventoryPorts {
  exec?: InventoryExecFn;
  db?: Pick<DatabaseSync, 'prepare'>;
  repo?: DeviceRepo;
  timeoutMs?: number;
  onWarning?: (warning: string) => void;
  warnings?: string[];
}

export interface InventorySourceStatus {
  source: string;
  ok: boolean;
  error?: string;
}

export interface DetailedInventory {
  devices: DeviceTarget[];
  warnings: string[];
  sources: InventorySourceStatus[];
}

interface RawCandidate {
  platform: DevicePlatform;
  kind: DeviceKind;
  nativeId: string;
  name: string;
  osVersion: string;
  runtimeOrImage: string;
  modelIdentifier: string;
  state?: DeviceTargetState;
}

function defaultInventoryExec(): InventoryExecFn {
  return (argv, opts) =>
    new Promise((resolve) => {
      execFile(argv[0], argv.slice(1), {
        timeout: opts?.timeoutMs ?? 8000,
        maxBuffer: 16 * 1024 * 1024,
        shell: false,
        windowsHide: true,
      }, (err, stdout, stderr) => {
        if (!err) resolve({ exitCode: 0, stdout: String(stdout), stderr: String(stderr) });
        else {
          const rawCode = (err as NodeJS.ErrnoException).code;
          const code = typeof rawCode === 'number' ? rawCode : -1;
          resolve({ exitCode: code, stdout: String(stdout ?? ''), stderr: String(stderr ?? err.message ?? '') });
        }
      });
    });
}

export function parseSimctlDevicesJson(text: string): RawCandidate[] {
  const parsed = JSON.parse(text) as { devices?: Record<string, unknown> };
  const groups = parsed && typeof parsed === 'object' && parsed.devices && typeof parsed.devices === 'object' ? parsed.devices : {};
  const out: RawCandidate[] = [];
  for (const runtimeKey of Object.keys(groups)) {
    const list = Array.isArray(groups[runtimeKey]) ? (groups[runtimeKey] as unknown[]) : [];
    const m = /(?:iOS|IOS)[- ](\d+(?:-\d+)*)/.exec(runtimeKey);
    const osVersion = m ? m[1].replace(/-/g, '.') : '';
    for (const item of list) {
      if (!item || typeof item !== 'object') continue;
      const d = item as Record<string, unknown>;
      if (typeof d.udid !== 'string' || !d.udid || typeof d.name !== 'string') continue;
      let modelIdentifier = '';
      if (typeof d.deviceTypeIdentifier === 'string') modelIdentifier = d.deviceTypeIdentifier.split('.').pop() ?? '';
      const unavailable = d.isAvailable === false || d.state === 'Unavailable';
      out.push({
        platform: 'ios',
        kind: 'simulator',
        nativeId: d.udid,
        name: d.name,
        osVersion,
        runtimeOrImage: runtimeKey,
        modelIdentifier,
        ...(unavailable ? { state: 'offline' as DeviceTargetState } : {}),
      });
    }
  }
  return out;
}

export function parseXctraceDevicesText(text: string): RawCandidate[] {
  const out: RawCandidate[] = [];
  let inDevices = false;
  let sectionSeen = false;
  for (const rawLine of String(text).split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line) continue;
    if (/^==\s*Devices\s*==$/i.test(line)) { inDevices = true; sectionSeen = true; continue; }
    if (/^==\s*Simulators\s*==$/i.test(line) || line.startsWith('==')) { inDevices = false; continue; }
    if (!inDevices && sectionSeen) continue;
    if (inDevices && /^(Hardware|Devices)/i.test(line)) continue;
    const withVer = /^(.+?)\s+\((\d+(?:\.\d+)*)\)\s+\(([0-9A-Fa-f-]{8,})\)\s*$/.exec(line);
    if (withVer) {
      out.push({
        platform: 'ios',
        kind: 'physical',
        nativeId: withVer[3],
        name: withVer[1].trim(),
        osVersion: withVer[2],
        runtimeOrImage: '',
        modelIdentifier: '',
      });
      continue;
    }
    const noVer = /^(.+?)\s+\(([0-9A-Fa-f-]{16,})\)\s*$/.exec(line);
    if (noVer && inDevices) {
      out.push({
        platform: 'ios',
        kind: 'physical',
        nativeId: noVer[2],
        name: noVer[1].trim(),
        osVersion: '',
        runtimeOrImage: '',
        modelIdentifier: '',
      });
    }
  }
  return out;
}

export function parseAdbDevicesText(text: string): RawCandidate[] {
  const out: RawCandidate[] = [];
  for (const rawLine of String(text).split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line || line.startsWith('*') || /^List of devices attached/i.test(line)) continue;
    const parts = line.split(/\s+/);
    if (parts.length < 2) continue;
    const serial = parts[0];
    const status = parts[1];
    if (!/^[A-Za-z0-9_.:-]+$/.test(serial)) continue;
    const modelTok = parts.find((p) => p.startsWith('model:'));
    const productTok = parts.find((p) => p.startsWith('product:'));
    const model = modelTok ? modelTok.slice('model:'.length) : '';
    const kind: DeviceKind = serial.startsWith('emulator-') ? 'emulator' : 'physical';
    const st: DeviceTargetState | undefined = status === 'offline' || status === 'unauthorized' ? 'offline' : undefined;
    out.push({
      platform: 'android',
      kind,
      nativeId: serial,
      name: model || serial,
      osVersion: '',
      runtimeOrImage: productTok ? productTok.slice('product:'.length) : '',
      modelIdentifier: model,
      ...(st ? { state: st } : {}),
    });
  }
  return out;
}

export function parseAvdListText(text: string): RawCandidate[] {
  const out: RawCandidate[] = [];
  for (const rawLine of String(text).split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line || !/^[A-Za-z0-9_.-]+$/.test(line)) continue;
    out.push({
      platform: 'android',
      kind: 'emulator',
      nativeId: line,
      name: line,
      osVersion: '',
      runtimeOrImage: '',
      modelIdentifier: '',
    });
  }
  return out;
}

const SOURCES: Array<{ id: string; argv: string[]; parse: (stdout: string) => RawCandidate[] }> = [
  { id: 'ios-simulator', argv: ['xcrun', 'simctl', 'list', 'devices', '--json'], parse: parseSimctlDevicesJson },
  { id: 'ios-physical', argv: ['xcrun', 'xctrace', 'list', 'devices'], parse: parseXctraceDevicesText },
  { id: 'android-adb', argv: ['adb', 'devices', '-l'], parse: parseAdbDevicesText },
  { id: 'android-avd', argv: ['emulator', '-list-avds'], parse: parseAvdListText },
];

function hasManagedPrefix(platform: DevicePlatform, name: string): boolean {
  if (platform === 'ios') return name.startsWith('WB-');
  if (platform === 'android') return name.startsWith('wb_');
  return false;
}

export async function collectInventoryDetailed(ports: InventoryPorts = {}): Promise<DetailedInventory> {
  const exec = ports.exec ?? defaultInventoryExec();
  const warnings: string[] = ports.warnings ?? [];
  const sources: InventorySourceStatus[] = [];
  const candidates: RawCandidate[] = [];
  const timeoutMs = ports.timeoutMs ?? 8000;

  for (const src of SOURCES) {
    try {
      const r = await exec(src.argv, { timeoutMs });
      if (!r || r.exitCode !== 0) {
        const msg = `${src.id}: command failed exit=${r ? r.exitCode : 'none'} (${src.argv.join(' ')})`;
        warnings.push(msg);
        sources.push({ source: src.id, ok: false, error: msg });
        continue;
      }
      const parsed = src.parse(r.stdout ?? '');
      candidates.push(...parsed);
      sources.push({ source: src.id, ok: true });
    } catch (e) {
      const msg = `${src.id}: unavailable or timed out (${src.argv.join(' ')}): ${e instanceof Error ? e.message : String(e)}`;
      warnings.push(msg);
      sources.push({ source: src.id, ok: false, error: msg });
    }
  }

  for (const w of warnings) {
    try { ports.onWarning?.(w); } catch { /* ignore callback errors */ }
  }

  const dbRows = new Map<string, Record<string, unknown>>();
  const dbHandle = ports.db ?? ports.repo?.db;
  if (dbHandle) {
    try {
      const rows = dbHandle.prepare('SELECT id, platform, native_id, pool_id, owned_by_workbench FROM devices').all() as Array<Record<string, unknown>>;
      for (const r of rows) {
        dbRows.set(`${String(r.platform)}\u0000${String(r.native_id)}`, r);
      }
    } catch {
      warnings.push('devices table not available; ownedByWorkbench defaults to false for all devices');
    }
  }

  const seen = new Set<string>();
  const out: DeviceTarget[] = [];
  for (const c of candidates) {
    const key = `${c.platform}\u0000${c.nativeId}`;
    if (seen.has(key)) continue;
    seen.add(key);
    const row = dbRows.get(key);
    const ownedByWorkbench = Boolean(row && Number(row.owned_by_workbench) === 1 && hasManagedPrefix(c.platform, c.name));
    const id = row && typeof row.id === 'string' ? row.id : 'dev_' + crypto.createHash('sha256').update(key).digest('hex').slice(0, 16);
    const poolId = row && typeof row.pool_id === 'string' ? row.pool_id : 'default';
    const target = DeviceTargetSchema.parse({
      id,
      platform: c.platform,
      kind: c.kind,
      nativeId: c.nativeId,
      name: c.name,
      osVersion: c.osVersion,
      runtimeOrImage: c.runtimeOrImage,
      modelIdentifier: c.modelIdentifier,
      ownedByWorkbench,
      poolId,
      capabilities: computeDeviceCapabilities(c.platform, c.kind),
      ...(c.state !== undefined ? { state: DeviceTargetStateSchema.parse(c.state) } : {}),
    });
    out.push(target);
  }

  return { devices: out, warnings, sources };
}

export async function collectInventory(ports: InventoryPorts = {}): Promise<DeviceTarget[]> {
  const detailed = await collectInventoryDetailed(ports);
  Object.defineProperty(detailed.devices, 'warnings', {
    value: detailed.warnings,
    enumerable: false,
    writable: false,
  });
  return detailed.devices;
}
