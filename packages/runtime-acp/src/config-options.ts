import type { ClientContext } from '@agentclientprotocol/sdk';
import type {
  InitialSessionConfigOption,
  SessionConfigOption,
  SessionModeState,
} from '@agentclientprotocol/sdk';

export interface LegacyModelInfo {
  modelId: string;
  name?: string;
  description?: string | null;
}

export interface LegacyModelsState {
  currentModelId: string;
  availableModels: LegacyModelInfo[];
}

export function extractLegacyModelsState(raw: unknown): LegacyModelsState | undefined {
  if (!raw || typeof raw !== 'object') return undefined;
  const o = raw as Record<string, unknown>;
  if (typeof o.currentModelId !== 'string' || !Array.isArray(o.availableModels)) return undefined;
  const availableModels: LegacyModelInfo[] = [];
  for (const item of o.availableModels) {
    if (item && typeof item === 'object' && typeof (item as Record<string, unknown>).modelId === 'string') {
      const r = item as Record<string, unknown>;
      availableModels.push({
        modelId: r.modelId as string,
        ...(typeof r.name === 'string' ? { name: r.name } : {}),
        ...(typeof r.description === 'string' || r.description === null ? { description: r.description } : {}),
      });
    }
  }
  return { currentModelId: o.currentModelId, availableModels };
}
import type { SessionConfigPatch, SessionConfigState } from '@wb/contracts/agent';
import { AcpRuntimeError, toAcpRuntimeError } from './errors.js';

export type ConfigSelectorKind = 'model' | 'thinking' | 'mode' | 'custom';

export interface ConfigOptionQuery {
  category?: string;
  id?: string;
  fallbackIds?: readonly string[];
}

/**
 * Matches by semantic `category` first, then `id` (never assume thinking id === 'thinking': omp uses id='thinking'
 * and Codex uses id='reasoning_effort', both with category='thought_level').
 */
export function findConfigOptionByQuery(configOptions: readonly SessionConfigOption[] | undefined, query: ConfigOptionQuery): SessionConfigOption | undefined {
  if (!configOptions || configOptions.length === 0) return undefined;
  if (query.category) {
    const byCat = configOptions.find((o) => (o.category ?? undefined) === query.category);
    if (byCat) return byCat;
  }
  const ids = [query.id, ...(query.fallbackIds ?? [])].filter((x): x is string => typeof x === 'string' && x.length > 0);
  for (const id of ids) {
    const byId = configOptions.find((o) => o.id === id);
    if (byId) return byId;
  }
  return undefined;
}

export function optionCurrentValue(opt: SessionConfigOption | undefined): string | number | boolean | undefined {
  if (!opt) return undefined;
  return opt.currentValue as string | number | boolean | undefined;
}

export function isSelectOption(opt: SessionConfigOption | undefined): opt is SessionConfigOption & { type: 'select' } {
  return Boolean(opt && opt.type === 'select');
}

export function selectOptionValues(opt: SessionConfigOption | undefined): string[] {
  if (!isSelectOption(opt)) return [];
  const opts = opt.options as unknown;
  if (!Array.isArray(opts)) return [];
  const out: string[] = [];
  for (const item of opts) {
    if (item && typeof item === 'object') {
      if ('value' in item && typeof (item as { value?: unknown }).value === 'string') out.push((item as { value: string }).value);
      else if ('options' in item && Array.isArray((item as { options?: unknown }).options)) {
        for (const sub of (item as { options: unknown[] }).options) {
          if (sub && typeof sub === 'object' && 'value' in sub && typeof (sub as { value?: unknown }).value === 'string') out.push((sub as { value: string }).value);
        }
      }
    }
  }
  return out;
}

export interface PlannedConfigUpdate {
  kind: ConfigSelectorKind;
  option?: SessionConfigOption;
  configId?: string;
  value: string | number | boolean;
}

export function planConfigUpdates(
  patch: SessionConfigPatch,
  configOptions: readonly SessionConfigOption[] | undefined,
): { viaConfigOptions: PlannedConfigUpdate[]; legacyMode?: string; legacyModel?: string } {
  const viaConfigOptions: PlannedConfigUpdate[] = [];
  let legacyMode: string | undefined;
  let legacyModel: string | undefined;

  if (patch.mode !== undefined) {
    const opt = findConfigOptionByQuery(configOptions, { category: 'mode', id: 'mode' });
    if (opt) viaConfigOptions.push({ kind: 'mode', option: opt, configId: opt.id, value: patch.mode });
    else legacyMode = patch.mode;
  }
  if (patch.model !== undefined) {
    const opt = findConfigOptionByQuery(configOptions, { category: 'model', id: 'model' });
    if (opt) viaConfigOptions.push({ kind: 'model', option: opt, configId: opt.id, value: patch.model });
    else legacyModel = patch.model;
  }
  if (patch.thinkingLevel !== undefined) {
    const opt = findConfigOptionByQuery(configOptions, { category: 'thought_level', id: 'thinking', fallbackIds: ['reasoning_effort', 'thought_level'] });
    if (opt) viaConfigOptions.push({ kind: 'thinking', option: opt, configId: opt.id, value: patch.thinkingLevel });
  }
  for (const [key, value] of Object.entries(patch.configOptions ?? {})) {
    if (value === undefined) continue;
    const opt = findConfigOptionByQuery(configOptions, { id: key, category: key });
    if (opt) viaConfigOptions.push({ kind: 'custom', option: opt, configId: opt.id, value });
    else if (key === 'model' && typeof value === 'string') legacyModel = value;
    else if (key === 'mode' && typeof value === 'string') legacyMode = value;
    else {
      viaConfigOptions.push({ kind: 'custom', configId: key, value });
    }
  }
  return {
    viaConfigOptions,
    ...(legacyMode !== undefined ? { legacyMode } : {}),
    ...(legacyModel !== undefined ? { legacyModel } : {}),
  };
}

export function buildSetConfigOptionParams(sessionId: string, configId: string, value: string | number | boolean, opt?: SessionConfigOption) {
  if (opt?.type === 'boolean' || typeof value === 'boolean') {
    return { sessionId, configId, type: 'boolean' as const, value: Boolean(value) };
  }
  return { sessionId, configId, value: String(value) };
}

export async function rpcSetConfigOption(
  ctx: ClientContext,
  sessionId: string,
  configId: string,
  value: string | number | boolean,
  opt?: SessionConfigOption,
  signal?: AbortSignal,
): Promise<{ configOptions?: SessionConfigOption[] }> {
  const params = buildSetConfigOptionParams(sessionId, configId, value, opt);
  try {
    const res = await ctx.request('session/set_config_option', params, signal ? { cancellationSignal: signal } : {});
    const obj = (res ?? {}) as { configOptions?: SessionConfigOption[] };
    return Array.isArray(obj.configOptions) ? { configOptions: obj.configOptions } : {};
  } catch (err) {
    throw toAcpRuntimeError(err, 'INFRA_ERROR', 'set_config_option_failed');
  }
}

export function toInitialConfigOptions(
  configOptions: readonly SessionConfigOption[] | undefined,
  desired: { model?: string; thinkingLevel?: string; mode?: string; configOptions?: Record<string, string | number | boolean> },
  allowBoolean: boolean,
): InitialSessionConfigOption[] {
  const out: InitialSessionConfigOption[] = [];
  const seen = new Set<string>();
  const push = (configId: string, value: string | number | boolean, opt?: SessionConfigOption) => {
    if (seen.has(configId)) return;
    if ((opt?.type === 'boolean' || typeof value === 'boolean') && !allowBoolean) return;
    seen.add(configId);
    if (opt?.type === 'boolean' || typeof value === 'boolean') {
      out.push({ configId, type: 'boolean', value: Boolean(value) });
    } else {
      out.push({ configId, value: String(value) });
    }
  };

  if (desired.mode !== undefined) {
    const opt = findConfigOptionByQuery(configOptions, { category: 'mode', id: 'mode' });
    if (opt) push(opt.id, desired.mode, opt);
  }
  if (desired.model !== undefined) {
    const opt = findConfigOptionByQuery(configOptions, { category: 'model', id: 'model' });
    if (opt) push(opt.id, desired.model, opt);
  }
  if (desired.thinkingLevel !== undefined) {
    const opt = findConfigOptionByQuery(configOptions, { category: 'thought_level', id: 'thinking', fallbackIds: ['reasoning_effort'] });
    if (opt) push(opt.id, desired.thinkingLevel, opt);
  }
  for (const [k, v] of Object.entries(desired.configOptions ?? {})) {
    if (v === undefined) continue;
    const opt = findConfigOptionByQuery(configOptions, { id: k, category: k });
    if (opt) push(opt.id, v, opt);
  }
  return out;
}

export function deriveConfigStateFromSessionResult(
  result: Record<string, unknown> | undefined,
  prev: SessionConfigState | undefined,
  now: number,
): { state: SessionConfigState; configOptions: SessionConfigOption[]; modes?: SessionModeState; models?: LegacyModelsState } {
  const rawCfg = Array.isArray(result?.configOptions) ? (result!.configOptions as SessionConfigOption[]) : undefined;
  const configOptions = rawCfg ?? [];
  const modes = (result?.modes ?? undefined) as SessionModeState | undefined;
  const models = extractLegacyModelsState(result?.models);

  const modelOpt = findConfigOptionByQuery(configOptions, { category: 'model', id: 'model' });
  const thinkOpt = findConfigOptionByQuery(configOptions, { category: 'thought_level', id: 'thinking', fallbackIds: ['reasoning_effort'] });
  const modeOpt = findConfigOptionByQuery(configOptions, { category: 'mode', id: 'mode' });

  const modelVal = optionCurrentValue(modelOpt) ?? (typeof models?.currentModelId === 'string' ? models.currentModelId : prev?.model);
  const thinkVal = optionCurrentValue(thinkOpt);
  const modeVal = optionCurrentValue(modeOpt) ?? (typeof modes?.currentModeId === 'string' ? modes.currentModeId : prev?.mode);

  const flatOptions: Record<string, unknown> = { ...prev?.configOptions };
  for (const o of configOptions) {
    const v = optionCurrentValue(o);
    if (v !== undefined) {
      flatOptions[o.id] = v;
      if (o.category) flatOptions[o.category] = v;
    }
  }

  return {
    state: {
      ...(typeof modelVal === 'string' ? { model: modelVal } : {}),
      ...(typeof thinkVal === 'string' ? { thinkingLevel: thinkVal } : {}),
      ...(typeof modeVal === 'string' ? { mode: modeVal } : {}),
      configOptions: flatOptions,
      updatedAt: now,
    },
    configOptions,
    ...(modes ? { modes } : {}),
    ...(models ? { models } : {}),
  };
}

// ---------------------------------------------------------------------------
// Legacy config isolation section (session/set_mode and legacy session/set_model).
// Kept isolated here inside config-options.ts because plan/tasks/M1.json M1-ACP-02
// `files` and plan/package-exports-contract.json `runtime-acp.subpaths` do not list
// src/legacy-config.ts / ./legacy-config (strict file ownership forbids creating it).
// Never called unless caller explicitly routes legacy capability fallback here.
// ---------------------------------------------------------------------------

export async function legacySetModeRpc(
  ctx: ClientContext,
  sessionId: string,
  modeId: string,
  modesState?: SessionModeState,
  signal?: AbortSignal,
): Promise<SessionModeState | undefined> {
  if (modesState && Array.isArray(modesState.availableModes) && modesState.availableModes.length > 0) {
    const known = modesState.availableModes.some((m) => m.id === modeId);
    if (!known) {
      throw new AcpRuntimeError(`mode '${modeId}' is not in agent availableModes`, {
        domainCode: 'INVALID_INPUT',
        reasonCode: 'unknown_legacy_mode',
        rpcCode: -32602,
      });
    }
  }
  try {
    const res = await ctx.request('session/set_mode', { sessionId, modeId }, signal ? { cancellationSignal: signal } : {});
    const obj = (res ?? {}) as { modes?: SessionModeState };
    if (obj.modes) return obj.modes;
    if (modesState) return { ...modesState, currentModeId: modeId };
    return undefined;
  } catch (err) {
    throw toAcpRuntimeError(err, 'INFRA_ERROR', 'legacy_set_mode_failed');
  }
}

export async function legacySetModelRpc(
  ctx: ClientContext,
  sessionId: string,
  modelId: string,
  modelsState?: LegacyModelsState,
  signal?: AbortSignal,
): Promise<LegacyModelsState | undefined> {
  if (modelsState && Array.isArray(modelsState.availableModels) && modelsState.availableModels.length > 0) {
    const known = modelsState.availableModels.some((m) => m.modelId === modelId);
    if (!known) {
      throw new AcpRuntimeError(`model '${modelId}' is not in agent availableModels`, {
        domainCode: 'INVALID_INPUT',
        reasonCode: 'unknown_legacy_model',
        rpcCode: -32602,
      });
    }
  }
  try {
    const res = await ctx.request<Record<string, unknown>, Record<string, unknown>>('session/set_model', { sessionId, modelId }, signal ? { cancellationSignal: signal } : {});
    const obj = (res ?? {}) as { models?: LegacyModelsState };
    if (obj.models) return obj.models;
    if (modelsState) return { ...modelsState, currentModelId: modelId };
    return undefined;
  } catch (err) {
    throw toAcpRuntimeError(err, 'INFRA_ERROR', 'legacy_set_model_failed');
  }
}
