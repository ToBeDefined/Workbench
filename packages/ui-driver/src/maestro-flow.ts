export const MAX_MAESTRO_FLOW_BYTES = 256 * 1024;
export const DEFAULT_MAX_MAESTRO_STEPS = 200;
const ABSOLUTE_MAX_STEPS = 1000;

// Pure UI actions and assertions whitelist. Deliberately excludes runScript/evalScript/shell and external runFlow.
const ALLOWED_FLOW_COMMANDS = new Set([
  'tapOn',
  'longPressOn',
  'doubleTapOn',
  'swipe',
  'scroll',
  'scrollUntilVisible',
  'back',
  'pressKey',
  'hideKeyboard',
  'inputText',
  'inputRandomText',
  'eraseText',
  'assertVisible',
  'assertNotVisible',
  'assert',
  'waitForAnimationToEnd',
  'extendedWaitUntil',
  'launchApp',
  'stopApp',
  'killApp',
  'openLink',
  'takeScreenshot',
  'repeat', // handled with strict maxRuns cap below, never scripts
]);

const REPEAT_ALLOWED = true;

export interface MaestroFlowValidationError {
  code: string;
  message: string;
  line?: number | undefined;
  command?: string | undefined;
}

export interface MaestroFlowValidationOptions {
  maxSteps?: number;
  maxBytes?: number;
  allowClearState?: boolean;
  allowRunFlow?: boolean;
  allowRepeat?: boolean;
}

export interface ParsedMaestroStep {
  command: string;
  value: unknown;
  line: number;
}

export interface ParsedMaestroFlow {
  appConfig: Record<string, unknown>;
  steps: ParsedMaestroStep[];
  hooks: Array<{ name: string; commands: unknown }>;
}

export interface MaestroFlowValidationResult {
  ok: boolean;
  errors: MaestroFlowValidationError[];
  stepCount: number;
  appId?: string | undefined;
}

const SCRIPT_COMMANDS = new Set(['runScript', 'evalScript', 'runScriptOnDevice']);

function stripYamlComment(s: string): string {
  let inSingle = false;
  let inDouble = false;
  for (let i = 0; i < s.length; i++) {
    const c = s[i];
    if (c === "'" && !inDouble) inSingle = !inSingle;
    else if (c === '"' && !inSingle) inDouble = !inDouble;
    else if (c === '#' && !inSingle && !inDouble && (i === 0 || /\s/.test(s[i - 1]))) {
      return s.slice(0, i).trimEnd();
    }
  }
  return s;
}

function parseScalar(raw: string): unknown {
  const s = stripYamlComment(raw).trim();
  if (s === '' || s === 'null' || s === '~') return null;
  if (s === 'true') return true;
  if (s === 'false') return false;
  if (/^-?\d+(\.\d+)?$/.test(s)) return Number(s);
  if ((s.startsWith('"') && s.endsWith('"')) || (s.startsWith("'") && s.endsWith("'"))) {
    return s.slice(1, -1);
  }
  if (s.startsWith('{') && s.endsWith('}')) {
    const inner = s.slice(1, -1).trim();
    const obj: Record<string, unknown> = {};
    if (inner) {
      for (const part of splitInlineList(inner)) {
        const colon = part.indexOf(':');
        if (colon > 0) {
          const k = part.slice(0, colon).trim().replace(/^['"]|['"]$/g, '');
          obj[k] = parseScalar(part.slice(colon + 1));
        }
      }
    }
    return obj;
  }
  if (s.startsWith('[') && s.endsWith(']')) {
    const inner = s.slice(1, -1).trim();
    return inner ? splitInlineList(inner).map(parseScalar) : [];
  }
  return s;
}

function splitInlineList(s: string): string[] {
  const parts: string[] = [];
  let depth = 0;
  let inS = false;
  let inD = false;
  let start = 0;
  for (let i = 0; i < s.length; i++) {
    const c = s[i];
    if (c === "'" && !inD) inS = !inS;
    else if (c === '"' && !inS) inD = !inD;
    if (!inS && !inD) {
      if (c === '[' || c === '{') depth += 1;
      else if (c === ']' || c === '}') depth -= 1;
      else if (c === ',' && depth === 0) {
        parts.push(s.slice(start, i).trim());
        start = i + 1;
      }
    }
  }
  parts.push(s.slice(start).trim());
  return parts.filter(Boolean);
}

function indentOf(line: string): number {
  let n = 0;
  while (n < line.length && line[n] === ' ') n += 1;
  return n;
}

function parseNestedValue(lines: string[], startIdx: number, baseIndent: number): { value: unknown; nextIdx: number } {
  const collected: string[] = [];
  let i = startIdx;
  while (i < lines.length) {
    const raw = lines[i];
    if (raw.trim() === '') { i += 1; continue; }
    if (indentOf(raw) <= baseIndent) break;
    collected.push(raw);
    i += 1;
  }
  if (collected.length === 0) return { value: null, nextIdx: i };

  const firstNonEmpty = collected.find((l) => l.trim() !== '') ?? '';
  const listMatch = /^\s*-\s*/.test(firstNonEmpty);
  if (listMatch) {
    const items: unknown[] = [];
    for (const l of collected) {
      const t = l.trim();
      if (!t.startsWith('-')) continue;
      const body = t.slice(1).trim();
      if (/^[A-Za-z_][A-Za-z0-9_]*\s*:/.test(body)) {
        const colon = body.indexOf(':');
        items.push({ [body.slice(0, colon).trim()]: parseScalar(body.slice(colon + 1)) });
      } else {
        items.push(parseScalar(body));
      }
    }
    return { value: items, nextIdx: i };
  }

  const allKeyValue = collected.filter((l) => l.trim() !== '').every((l) => /^[^:]+:\s*/.test(l.trim()) && !l.trim().startsWith('-'));
  if (allKeyValue) {
    const obj: Record<string, unknown> = {};
    for (const l of collected) {
      const t = l.trim();
      if (!t) continue;
      const colon = t.indexOf(':');
      obj[t.slice(0, colon).trim().replace(/^['"]|['"]$/g, '')] = parseScalar(t.slice(colon + 1));
    }
    return { value: obj, nextIdx: i };
  }

  return { value: collected.map((l) => l.trim()).join('\n'), nextIdx: i };
}

export function parseMaestroFlowStructure(yamlText: string): ParsedMaestroFlow {
  const lines = String(yamlText ?? '').split(/\r?\n/);
  const appConfig: Record<string, unknown> = {};
  const steps: ParsedMaestroStep[] = [];
  const hooks: Array<{ name: string; commands: unknown }> = [];

  let i = 0;
  while (i < lines.length) {
    const raw = lines[i];
    const t = raw.trim();
    if (!t || t.startsWith('#')) { i += 1; continue; }
    if (t === '---') { i += 1; continue; }
    if (t === '...') break;

    if (t.startsWith('- ')) {
      const lineNo = i + 1;
      const body = t.slice(2).trim();
      const m = /^([A-Za-z_][A-Za-z0-9_]*)\s*(?::\s*(.*))?$/.exec(body);
      if (m) {
        const cmd = m[1];
        const inlineVal = m[2] ?? '';
        let value: unknown;
        let next = i + 1;
        if (inlineVal !== '') {
          value = parseScalar(inlineVal);
          // Skip any continuation scalar block belonging to this step for step counting purposes only (nested commands handled separately).
          while (next < lines.length && lines[next].trim() !== '' && indentOf(lines[next]) > indentOf(raw)) next += 1;
        } else {
          const parsed = parseNestedValue(lines, i + 1, indentOf(raw));
          value = parsed.value;
          next = parsed.nextIdx;
        }
        steps.push({ command: cmd, value, line: lineNo });
        i = next;
        continue;
      }
    }

    if (!t.startsWith('-')) {
      const colon = t.indexOf(':');
      if (colon > 0) {
        const key = t.slice(0, colon).trim().replace(/^['"]|['"]$/g, '');
        const val = t.slice(colon + 1).trim();
        if (key === 'onFlowStart' || key === 'onFlowComplete' || key === 'onFlowError') {
          if (val === '' || val.startsWith('[')) {
            const p = parseNestedValue(lines, i + 1, indentOf(raw));
            hooks.push({ name: key, commands: p.value });
            i = p.nextIdx;
            continue;
          }
          hooks.push({ name: key, commands: parseScalar(val) });
        } else {
          appConfig[key] = parseScalar(val);
        }
      }
    }
    i += 1;
  }

  return { appConfig, steps, hooks };
}

function validateCommandEntry(command: string, value: unknown, line: number, opts: Required<Pick<MaestroFlowValidationOptions, 'allowClearState' | 'allowRunFlow' | 'allowRepeat'>>, errors: MaestroFlowValidationError[], depth: number): number {
  if (depth > 8) {
    errors.push({ code: 'FLOW_NESTING_TOO_DEEP', message: 'flow nesting exceeds depth 8', line, command });
    return 0;
  }

  if (SCRIPT_COMMANDS.has(command)) {
    errors.push({ code: 'DISALLOWED_SCRIPT_COMMAND', message: `'${command}' executes arbitrary scripts/shell and is forbidden by default`, line, command });
    return 1;
  }
  if (command === 'runFlow') {
    if (!opts.allowRunFlow) {
      errors.push({ code: 'DISALLOWED_EXTERNAL_FLOW', message: 'runFlow loading external flow files requires explicit allowRunFlow=true', line, command });
      return 1;
    }
    return 1;
  }
  if (command === 'clearState' || command === 'clearAppData') {
    if (!opts.allowClearState) {
      errors.push({ code: 'CLEAR_STATE_FORBIDDEN', message: `'${command}' erases app state and requires explicit allowClearState=true`, line, command });
      return 1;
    }
    return 1;
  }
  if (command === 'repeat') {
    if (!opts.allowRepeat || !REPEAT_ALLOWED) {
      errors.push({ code: 'DISALLOWED_REPEAT', message: 'repeat blocks are disabled by policy', line, command });
      return 1;
    }
    const maxTimes = isRecordVal(value) && typeof value.times === 'number' ? value.times : 10;
    if (maxTimes > 50) {
      errors.push({ code: 'REPEAT_LIMIT_EXCEEDED', message: `repeat times ${maxTimes} exceeds cap 50`, line, command });
    }
    if (isRecordVal(value) && Array.isArray(value.commands)) {
      return validateSubCommands(value.commands, line, opts, errors, depth + 1);
    }
    return 1;
  }

  if (!ALLOWED_FLOW_COMMANDS.has(command)) {
    errors.push({ code: 'COMMAND_NOT_IN_WHITELIST', message: `command '${command}' is not in the allowed Maestro UI/assertion whitelist`, line, command });
    return 1;
  }

  if (command === 'openLink' && typeof value === 'string' && /[\r\n\0]/.test(value)) {
    errors.push({ code: 'INVALID_URL_VALUE', message: 'openLink URL contains control characters', line, command });
  }

  // Nested commands blocks inside safe wrappers if present.
  if (isRecordVal(value) && Array.isArray(value.commands)) {
    return 1 + validateSubCommands(value.commands, line, opts, errors, depth + 1);
  }

  const strVal = typeof value === 'string' ? value : JSON.stringify(value ?? '');
  if (strVal.length > 8192) {
    errors.push({ code: 'STEP_VALUE_TOO_LARGE', message: `step '${command}' argument exceeds 8192 characters`, line, command });
  }
  return 1;
}

function isRecordVal(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

function validateSubCommands(list: unknown[], line: number, opts: Required<Pick<MaestroFlowValidationOptions, 'allowClearState' | 'allowRunFlow' | 'allowRepeat'>>, errors: MaestroFlowValidationError[], depth: number): number {
  let count = 0;
  for (const item of list.slice(0, 200)) {
    if (typeof item === 'string') {
      const m = /^([A-Za-z_][A-Za-z0-9_]*)\s*:/.exec(item);
      count += validateCommandEntry(m ? m[1] : item, m ? item.slice(item.indexOf(':') + 1).trim() : null, line, opts, errors, depth);
    } else if (isRecordVal(item)) {
      for (const [k, v] of Object.entries(item)) {
        count += validateCommandEntry(k, v, line, opts, errors, depth);
      }
    } else {
      errors.push({ code: 'INVALID_STEP_ITEM', message: 'nested command item is invalid', line });
    }
  }
  return count;
}

export function validateMaestroFlow(yamlText: string, opts: MaestroFlowValidationOptions = {}): MaestroFlowValidationResult {
  const maxBytes = Math.min(1024 * 1024, Math.max(1024, opts.maxBytes ?? MAX_MAESTRO_FLOW_BYTES));
  const maxSteps = Math.min(ABSOLUTE_MAX_STEPS, Math.max(1, Math.floor(opts.maxSteps ?? DEFAULT_MAX_MAESTRO_STEPS)));
  const errors: MaestroFlowValidationError[] = [];

  if (typeof yamlText !== 'string') {
    return { ok: false, errors: [{ code: 'FLOW_NOT_STRING', message: 'Maestro flow content must be a string' }], stepCount: 0 };
  }

  const byteLen = Buffer.byteLength(yamlText, 'utf8');
  if (byteLen > maxBytes) {
    errors.push({ code: 'FLOW_FILE_TOO_LARGE', message: `flow size ${byteLen} bytes exceeds limit ${maxBytes} bytes` });
    return { ok: false, errors, stepCount: 0 };
  }

  const policy = {
    allowClearState: opts.allowClearState === true,
    allowRunFlow: opts.allowRunFlow === true,
    allowRepeat: opts.allowRepeat !== false,
  };

  const parsed = parseMaestroFlowStructure(yamlText);
  let countedSteps = 0;
  for (const s of parsed.steps) {
    countedSteps += validateCommandEntry(s.command, s.value, s.line, policy, errors, 0);
  }
  for (const h of parsed.hooks) {
    if (Array.isArray(h.commands)) countedSteps += validateSubCommands(h.commands, 0, policy, errors, 1);
    else if (isRecordVal(h.commands)) {
      for (const [k, v] of Object.entries(h.commands)) countedSteps += validateCommandEntry(k, v, 0, policy, errors, 1);
    }
  }

  // Defense-in-depth line scan for inline/script keys inside nested YAML structures our simple parser may not model.
  const scriptKeyRe = /(?:^|\s|-\s)(runScript|evalScript)\s*:/gm;
  let scriptHit: RegExpExecArray | null;
  while ((scriptHit = scriptKeyRe.exec(yamlText)) !== null) {
    if (!errors.some((e) => e.code === 'DISALLOWED_SCRIPT_COMMAND' && e.message.includes(scriptHit![1]))) {
      errors.push({ code: 'DISALLOWED_SCRIPT_COMMAND', message: `'${scriptHit[1]}' is forbidden in Maestro flows` });
    }
  }

  if (countedSteps > maxSteps) {
    errors.push({ code: 'TOO_MANY_FLOW_STEPS', message: `flow has ${countedSteps} steps exceeding limit ${maxSteps}` });
  }
  if (parsed.steps.length === 0) {
    errors.push({ code: 'EMPTY_FLOW_STEPS', message: 'Maestro flow contains zero steps after config header' });
  }

  const appId = typeof parsed.appConfig.appId === 'string' ? parsed.appConfig.appId : undefined;
  return { ok: errors.length === 0, errors, stepCount: countedSteps, ...(appId !== undefined ? { appId } : {}) };
}
