import fs from 'node:fs';
import path from 'node:path';
import { randomUUID } from 'node:crypto';
import { OmpRpcError } from './errors.js';

export const APPROVAL_MODES = ['always-ask', 'always-ask-cached', 'write', 'yolo'] as const;
export type OmpApprovalMode = (typeof APPROVAL_MODES)[number];

export interface OmpOverlayOptions {
  maxConcurrency?: number;
  maxRuntimeMs?: number;
  softRequestBudget?: number;
  approvalMode?: OmpApprovalMode;
  allowNativeGoal?: boolean;
  extra?: Record<string, unknown>;
}

function isPlainObject(v: unknown): v is Record<string, unknown> {
  return v !== null && typeof v === 'object' && !Array.isArray(v);
}

function deepMerge(base: Record<string, unknown>, extra: Record<string, unknown>): Record<string, unknown> {
  const out: Record<string, unknown> = { ...base };
  for (const [k, v] of Object.entries(extra)) {
    if (isPlainObject(v) && isPlainObject(out[k])) out[k] = deepMerge(out[k] as Record<string, unknown>, v);
    else out[k] = v;
  }
  return out;
}

export function buildOverlayObject(options: OmpOverlayOptions = {}): Record<string, unknown> {
  const maxConcurrency = options.maxConcurrency ?? 4;
  const maxRuntimeMs = options.maxRuntimeMs ?? 30 * 60_000;
  const softRequestBudget = options.softRequestBudget ?? 200;
  for (const [label, val] of [['maxConcurrency', maxConcurrency], ['maxRuntimeMs', maxRuntimeMs], ['softRequestBudget', softRequestBudget]] as const) {
    if (!Number.isFinite(val) || val <= 0) {
      throw new OmpRpcError({ domainCode: 'INVALID_INPUT', reasonCode: 'invalid_overlay_budget', retryable: false, message: `Overlay ${label} must be a positive finite number, got ${val}` });
    }
  }

  const overlay: Record<string, unknown> = {
    task: {
      maxConcurrency,
      maxRuntimeMs,
      softRequestBudget,
    },
  };
  if (options.approvalMode !== undefined) {
    if (!APPROVAL_MODES.includes(options.approvalMode)) {
      throw new OmpRpcError({ domainCode: 'INVALID_INPUT', reasonCode: 'invalid_approval_mode', retryable: false, message: `Unsupported approvalMode "${options.approvalMode}"` });
    }
    overlay.tools = { approvalMode: options.approvalMode };
  }
  if (options.allowNativeGoal === true) {
    overlay.goal = { continuationModes: ['rpc'] };
  }
  return options.extra ? deepMerge(overlay, options.extra) : overlay;
}

function yamlScalar(value: unknown): string {
  if (value === null) return 'null';
  if (typeof value === 'number') {
    if (!Number.isFinite(value)) throw new Error('YAML numbers must be finite');
    return String(value);
  }
  if (typeof value === 'boolean') return value ? 'true' : 'false';
  if (typeof value === 'string') return JSON.stringify(value);
  throw new Error(`Unsupported YAML scalar type: ${typeof value}`);
}

function yamlKey(key: string): string {
  return /^[A-Za-z0-9_.-]+$/.test(key) ? key : JSON.stringify(key);
}

export function serializeYaml(value: unknown, indent = 0): string {
  const pad = ' '.repeat(indent);
  if (isPlainObject(value)) {
    const entries = Object.entries(value).sort(([a], [b]) => a.localeCompare(b));
    if (entries.length === 0) return `${pad}{}\n`;
    const lines: string[] = [];
    for (const [k, v] of entries) {
      if (isPlainObject(v) || Array.isArray(v)) {
        if (Array.isArray(v) && v.length === 0) {
          lines.push(`${pad}${yamlKey(k)}: []`);
        } else if (isPlainObject(v) && Object.keys(v).length === 0) {
          lines.push(`${pad}${yamlKey(k)}: {}`);
        } else {
          lines.push(`${pad}${yamlKey(k)}:`);
          lines.push(serializeYaml(v, indent + 2).trimEnd());
        }
      } else {
        lines.push(`${pad}${yamlKey(k)}: ${yamlScalar(v)}`);
      }
    }
    return lines.join('\n') + '\n';
  }
  if (Array.isArray(value)) {
    const lines: string[] = [];
    for (const item of value) {
      if (isPlainObject(item) || Array.isArray(item)) {
        const nested = serializeYaml(item, indent + 2);
        const firstLine = nested.split('\n')[0]!.trimStart();
        lines.push(`${pad}- ${firstLine}`);
        const rest = nested.split('\n').slice(1).filter((l) => l.length > 0);
        lines.push(...rest);
      } else {
        lines.push(`${pad}- ${yamlScalar(item)}`);
      }
    }
    return lines.join('\n') + '\n';
  }
  return `${pad}${yamlScalar(value)}\n`;
}

export function writeOverlayYamlFile(stateDir: string, overlay: Record<string, unknown>, fileNameHint?: string): string {
  const safeStateDir = path.resolve(stateDir);
  fs.mkdirSync(safeStateDir, { recursive: true, mode: 0o700 });
  try { fs.chmodSync(safeStateDir, 0o700); } catch {}

  const safeHint = (fileNameHint || 'default').replace(/[^A-Za-z0-9_-]/g, '_').slice(0, 64);
  const finalPath = path.join(safeStateDir, `omp-overlay-${safeHint}-${randomUUID().slice(0, 8)}.yml`);
  const tmpPath = `${finalPath}.tmp-${process.pid}`;
  const text = serializeYaml(overlay);
  fs.writeFileSync(tmpPath, text, { mode: 0o600, encoding: 'utf8' });
  try { fs.chmodSync(tmpPath, 0o600); } catch {}
  fs.renameSync(tmpPath, finalPath);
  return finalPath;
}
