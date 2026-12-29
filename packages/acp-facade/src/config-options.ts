export interface ConfigSelectOptionInput {
  id: string;
  name: string;
  currentValue: string;
  options: Array<{ value: string; name: string; description?: string }>;
  category?: string;
  description?: string;
}

export interface SessionConfigOptionObject {
  type: 'select' | 'boolean';
  id: string;
  name: string;
  currentValue: string | boolean;
  options?: Array<{ value: string; name: string; description?: string }>;
  category?: string;
  description?: string;
}

export function buildSelectConfigOption(input: ConfigSelectOptionInput): SessionConfigOptionObject {
  const opts = input.options.map((o) => ({
    value: o.value,
    name: o.name,
    ...(o.description !== undefined ? { description: o.description } : {}),
  }));
  if (input.currentValue && !opts.some((o) => o.value === input.currentValue)) {
    opts.unshift({ value: input.currentValue, name: input.currentValue });
  }
  return {
    type: 'select',
    id: input.id,
    name: input.name,
    currentValue: input.currentValue || opts[0]?.value || 'default',
    options: opts,
    ...(input.category !== undefined ? { category: input.category } : {}),
    ...(input.description !== undefined ? { description: input.description } : {}),
  };
}

export function buildBooleanConfigOption(input: { id: string; name: string; currentValue: boolean; category?: string; description?: string }): SessionConfigOptionObject {
  return {
    type: 'boolean',
    id: input.id,
    name: input.name,
    currentValue: input.currentValue,
    ...(input.category !== undefined ? { category: input.category } : {}),
    ...(input.description !== undefined ? { description: input.description } : {}),
  };
}

export function buildSessionConfigOptions(input: {
  model?: string;
  availableModels?: Array<{ id: string; name?: string } | string>;
  thinkingLevel?: string;
  availableThinkingLevels?: string[];
  mode?: string;
  availableModes?: Array<{ id: string; name?: string } | string>;
}): SessionConfigOptionObject[] {
  const out: SessionConfigOptionObject[] = [];

  const models = (input.availableModels ?? []).map((m) => (typeof m === 'string' ? { id: m, name: m } : { id: m.id, name: m.name ?? m.id }));
  if (models.length > 0 || (input.model && input.model.length > 0)) {
    out.push(
      buildSelectConfigOption({
        id: 'model',
        name: 'Model',
        category: 'model',
        currentValue: input.model ?? models[0]?.id ?? 'default',
        options: models.map((m) => ({ value: m.id, name: m.name })),
      })
    );
  }

  const levels = input.availableThinkingLevels ?? [];
  if (levels.length > 0 || (input.thinkingLevel && input.thinkingLevel.length > 0)) {
    out.push(
      buildSelectConfigOption({
        id: 'thought_level',
        name: 'Thinking level',
        category: 'thought_level',
        currentValue: input.thinkingLevel ?? levels[0] ?? 'medium',
        options: (levels.length > 0 ? levels : [input.thinkingLevel ?? 'medium']).map((l) => ({ value: l, name: l })),
      })
    );
  }

  const modes = (input.availableModes ?? []).map((m) => (typeof m === 'string' ? { id: m, name: m } : { id: m.id, name: m.name ?? m.id }));
  if (modes.length > 0 || (input.mode && input.mode.length > 0)) {
    out.push(
      buildSelectConfigOption({
        id: 'mode',
        name: 'Mode',
        category: 'mode',
        currentValue: input.mode ?? modes[0]?.id ?? 'default',
        options: modes.map((m) => ({ value: m.id, name: m.name })),
      })
    );
  }

  return out;
}

export function buildSessionModeState(currentModeId: string, availableModes: Array<{ id: string; name?: string; description?: string } | string>): { currentModeId: string; availableModes: Array<{ id: string; name: string; description?: string }> } {
  const list = availableModes.map((m) => {
    if (typeof m === 'string') return { id: m, name: m };
    return { id: m.id, name: m.name ?? m.id, ...(m.description !== undefined ? { description: m.description } : {}) };
  });
  const effectiveCurrent = currentModeId || list[0]?.id || 'default';
  if (!list.some((m) => m.id === effectiveCurrent)) {
    list.unshift({ id: effectiveCurrent, name: effectiveCurrent });
  }
  return { currentModeId: effectiveCurrent, availableModes: list };
}

export function buildConfigOptionUpdateNotification(sessionId: string, options: SessionConfigOptionObject[]): { sessionId: string; update: Record<string, unknown> } {
  return {
    sessionId,
    update: {
      sessionUpdate: 'config_option_update',
      configOptions: options,
    },
  };
}
