import fs from 'node:fs';
import path from 'node:path';

export interface ProviderModelEntry {
  provider?: string | undefined;
  model?: string | undefined;
  id?: string | undefined;
  name?: string | undefined;
  contextWindow?: number | undefined;
  maxTokens?: number | undefined;
  [key: string]: unknown;
}

export interface RenderRunnerModelsYmlInput {
  gatewayBaseUrl: string;
  providerModelEntries: ReadonlyArray<ProviderModelEntry> | Record<string, unknown>;
  defaultModel: string;
  bindingTokenEnvRef: string;
}

/**
 * YAML 1.2 is a superset of JSON; emitting via JSON.stringify avoids YAML indentation/escape injection
 * and is parsed identically by omp's YAML parser. Secrets are NEVER inlined: apiKey references env via
 * omp's native `{env:VAR_NAME}` interpolation syntax (verified from omp 19.x bundle: /\{env:([^}]+)\}/).
 */
export function renderRunnerModelsYml(input: RenderRunnerModelsYmlInput): string {
  if (!/^https?:\/\//.test(input.gatewayBaseUrl)) throw new Error('gatewayBaseUrl must be an http(s) URL');
  const envRef = input.bindingTokenEnvRef.replace(/[^A-Za-z0-9_]/g, '');
  if (!envRef) throw new Error('bindingTokenEnvRef must be a non-empty env var name');

  const providers: Record<string, { baseUrl: string; apiKey: string; models: Array<Record<string, unknown>> }> = {};

  const addEntry = (entry: ProviderModelEntry) => {
    const providerName = String(entry.provider ?? 'anthropic');
    const modelId = String(entry.id ?? entry.model ?? '');
    if (!providerName || !modelId) throw new Error('each providerModelEntry must provide provider and model/id');
    if (!providers[providerName]) {
      providers[providerName] = {
        baseUrl: input.gatewayBaseUrl,
        apiKey: `{env:${envRef}}`,
        models: [],
      };
    }
    providers[providerName].models.push({
      id: modelId,
      name: String(entry.name ?? modelId),
      ...(entry.contextWindow !== undefined ? { contextWindow: entry.contextWindow } : {}),
      ...(entry.maxTokens !== undefined ? { maxTokens: entry.maxTokens } : {}),
    });
  };

  if (Array.isArray(input.providerModelEntries)) {
    for (const e of input.providerModelEntries) addEntry(e);
  } else if (input.providerModelEntries && typeof input.providerModelEntries === 'object') {
    for (const [providerName, val] of Object.entries(input.providerModelEntries)) {
      if (Array.isArray(val)) {
        for (const item of val) {
          addEntry(typeof item === 'string' ? { provider: providerName, id: item } : { ...(item as ProviderModelEntry), provider: providerName });
        }
      } else if (typeof val === 'string') {
        addEntry({ provider: providerName, id: val });
      }
    }
  }

  const doc = {
    providers,
    defaultModel: input.defaultModel,
  };
  return JSON.stringify(doc, null, 2) + '\n';
}

export function writeRunnerModelsYmlFile(input: RenderRunnerModelsYmlInput & { filePath: string }): { filePath: string; cleanup(): void } {
  const abs = path.resolve(input.filePath);
  const text = renderRunnerModelsYml(input);
  fs.mkdirSync(path.dirname(abs), { recursive: true, mode: 0o700 });
  fs.writeFileSync(abs, text, { mode: 0o600 });
  fs.chmodSync(abs, 0o600);
  return {
    filePath: abs,
    cleanup() {
      try { fs.rmSync(abs, { force: true }); } catch { /* ignore */ }
    },
  };
}
