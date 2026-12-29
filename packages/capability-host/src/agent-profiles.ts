import fs from 'node:fs';
import path from 'node:path';
import { z } from 'zod';

export const AGENT_PROFILE_NAME_RE = /^[a-z0-9-]+$/;

export const AgentProfileSchema = z.object({
  name: z.string().regex(AGENT_PROFILE_NAME_RE, 'name must match [a-z0-9-]+'),
  description: z.string(),
  instructions: z.string().min(1),
  tools: z.array(z.string()).optional(),
  modelRole: z.string().optional(),
  thinking: z.string().optional(),
  outputSchema: z.union([z.record(z.string(), z.unknown()), z.string()]).optional(),
});

export type AgentProfileInput = z.infer<typeof AgentProfileSchema>;

export interface AgentProfilePolicyOptions {
  baseAllowedTools?: readonly string[] | undefined;
  allowedTools?: readonly string[] | undefined;
  role?: string | undefined;
  roleBaseTools?: readonly string[] | undefined;
  rolePolicy?: { baseAllowedTools?: readonly string[] | undefined; allowPatterns?: boolean | undefined } | undefined;
}

export const DEFAULT_ROLE_BASE_TOOLS: Readonly<Record<string, readonly string[]>> = Object.freeze({
  reviewer: Object.freeze(['wb_read_file', 'wb_search_text', 'wb_list_dir', 'wb_git_diff', 'wb_git_status', 'forge_get_diff', 'forge_get_discussions']),
  verifier: Object.freeze(['wb_read_file', 'wb_search_text', 'wb_run_command', 'wb_verify_run', 'wb_git_status']),
  implementer: Object.freeze(['wb_read_file', 'wb_search_text', 'wb_list_dir', 'wb_edit_file', 'wb_write_file', 'wb_run_command', 'wb_git_status', 'wb_git_diff', 'wb_git_commit', 'wb_verify_run']),
  developer: Object.freeze(['wb_read_file', 'wb_search_text', 'wb_list_dir', 'wb_edit_file', 'wb_write_file', 'wb_run_command', 'wb_git_status', 'wb_git_diff', 'wb_git_commit', 'wb_verify_run']),
  planner: Object.freeze(['wb_read_file', 'wb_search_text', 'wb_list_dir', 'wb_write_file']),
});

export interface LoadedAgentProfile {
  name: string;
  description: string;
  instructions: string;
  modelRole?: string | undefined;
  thinking?: string | undefined;
  outputSchema?: Record<string, unknown> | string | undefined;
  tools?: string[] | undefined;
  allowedTools: string[];
  rawTools: string[];
  removedTools: string[];
  rolePolicyApplied: boolean;
  sourcePath: string;
  format: 'markdown' | 'json';
}

export class AgentProfileError extends Error {
  readonly code: string;
  readonly issues?: unknown;

  constructor(message: string, code: string, issues?: unknown) {
    super(message);
    this.name = 'AgentProfileError';
    this.code = code;
    this.issues = issues;
  }
}

function unquoteScalar(raw: string): string {
  const s = raw.trim();
  if (s.length >= 2 && s.startsWith('"') && s.endsWith('"')) {
    try {
      return JSON.parse(s) as string;
    } catch {
      return s.slice(1, -1);
    }
  }
  if (s.length >= 2 && s.startsWith("'") && s.endsWith("'")) {
    return s.slice(1, -1).replace(/''/g, "'");
  }
  const commentIdx = s.indexOf(' #');
  return (commentIdx >= 0 ? s.slice(0, commentIdx) : s).trim();
}

function splitInlineArray(inner: string): string[] {
  const parts: string[] = [];
  let current = '';
  let quote: string | null = null;
  let depth = 0;
  for (let i = 0; i < inner.length; i += 1) {
    const ch = inner[i];
    if (quote) {
      current += ch;
      if (ch === quote && inner[i - 1] !== '\\') quote = null;
      continue;
    }
    if (ch === '"' || ch === "'") {
      quote = ch;
      current += ch;
      continue;
    }
    if (ch === '[' || ch === '{') depth += 1;
    if (ch === ']' || ch === '}') depth -= 1;
    if (ch === ',' && depth === 0) {
      parts.push(current.trim());
      current = '';
      continue;
    }
    current += ch;
  }
  if (current.trim().length > 0) parts.push(current.trim());
  return parts.filter((p) => p.length > 0);
}

function parseYamlScalar(raw: string): unknown {
  const s = raw.trim();
  if (!s) return '';
  if (s.startsWith('[') && s.endsWith(']')) {
    return splitInlineArray(s.slice(1, -1)).map((item) => parseYamlScalar(item));
  }
  if (s.startsWith('{') && s.endsWith('}')) {
    try {
      return JSON.parse(s) as unknown;
    } catch {
      const obj: Record<string, unknown> = {};
      for (const part of splitInlineArray(s.slice(1, -1))) {
        const idx = part.indexOf(':');
        if (idx > 0) obj[unquoteScalar(part.slice(0, idx))] = parseYamlScalar(part.slice(idx + 1));
      }
      return obj;
    }
  }
  return unquoteScalar(s);
}

export function parseSimpleYamlFrontmatter(text: string): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  const lines = text.replace(/\r\n/g, '\n').split('\n');
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    if (!line.trim() || line.trim().startsWith('#')) {
      i += 1;
      continue;
    }
    if (/^\s/.test(line)) {
      i += 1;
      continue;
    }
    const m = /^([A-Za-z0-9_-]+):\s*(.*)$/.exec(line);
    if (!m) {
      i += 1;
      continue;
    }
    const key = m[1];
    const rest = m[2];
    if (rest === '' || rest === '|' || rest === '>-' || rest === '>') {
      const subLines: string[] = [];
      let j = i + 1;
      while (j < lines.length && (lines[j].trim() === '' || /^\s+/.test(lines[j]))) {
        subLines.push(lines[j]);
        j += 1;
      }
      const nonEmpty = subLines.filter((l) => l.trim().length > 0);
      const isList = nonEmpty.length > 0 && nonEmpty.every((l) => l.trim().startsWith('- '));
      if (isList) {
        out[key] = nonEmpty.map((l) => parseYamlScalar(l.trim().slice(2)));
      } else if (rest === '') {
        const kv: Record<string, unknown> = {};
        for (const l of nonEmpty) {
          const idx = l.indexOf(':');
          if (idx > 0) kv[unquoteScalar(l.trim().slice(0, idx))] = parseYamlScalar(l.trim().slice(idx + 1));
        }
        out[key] = Object.keys(kv).length > 0 ? kv : subLines.join('\n').trim();
      } else {
        out[key] = subLines.map((l) => l.replace(/^\s{2}/, '')).join(rest === '|' ? '\n' : ' ').trim();
      }
      i = j;
      continue;
    }
    out[key] = parseYamlScalar(rest);
    i += 1;
  }
  return out;
}

export function parseAgentProfileText(text: string, sourceName = 'profile'): { data: AgentProfileInput; format: 'markdown' | 'json' } {
  const trimmed = text.trim();
  let raw: Record<string, unknown>;
  let format: 'markdown' | 'json' = 'json';

  if (trimmed.startsWith('{')) {
    try {
      raw = JSON.parse(trimmed) as Record<string, unknown>;
    } catch (err) {
      throw new AgentProfileError(`Invalid JSON profile (${sourceName}): ${(err as Error).message}`, 'PROFILE_PARSE_ERROR');
    }
  } else {
    format = 'markdown';
    const normalized = text.replace(/\r\n/g, '\n');
    if (!normalized.startsWith('---\n')) {
      throw new AgentProfileError(`Markdown agent profile (${sourceName}) must start with YAML frontmatter ---`, 'PROFILE_FRONTMATTER_MISSING');
    }
    const lines = normalized.split('\n');
    let closeIdx = -1;
    for (let i = 1; i < lines.length; i += 1) {
      if (lines[i].trim() === '---' || lines[i].trim() === '...') {
        closeIdx = i;
        break;
      }
    }
    if (closeIdx < 0) {
      throw new AgentProfileError(`Unclosed YAML frontmatter in ${sourceName}`, 'PROFILE_FRONTMATTER_UNCLOSED');
    }
    const fm = parseSimpleYamlFrontmatter(lines.slice(1, closeIdx).join('\n'));
    const body = lines.slice(closeIdx + 1).join('\n').trim();
    raw = { ...fm };
    if (typeof raw.instructions !== 'string' || raw.instructions.trim().length === 0) {
      raw.instructions = body;
    } else if (body.length > 0) {
      raw.instructions = body;
    }
    if (typeof raw.description !== 'string') raw.description = '';
  }

  const parsed = AgentProfileSchema.safeParse(raw);
  if (!parsed.success) {
    throw new AgentProfileError(`Agent profile validation failed (${sourceName}): ${parsed.error.issues.map((i) => `${i.path.join('.')}: ${i.message}`).join('; ')}`, 'PROFILE_VALIDATION_FAILED', parsed.error.issues);
  }
  return { data: parsed.data, format };
}

function globMatches(pattern: string, value: string): boolean {
  const escaped = pattern.replace(/[.+^${}()|[\]\\]/g, '\\$&').replace(/\*/g, '.*').replace(/\?/g, '.');
  return new RegExp(`^${escaped}$`).test(value);
}

export function isDangerousToolPattern(tool: string): boolean {
  const t = tool.trim();
  if (!t || t.includes('\0') || /\s/.test(t) || t.startsWith('--')) return true;
  if (t === '*') return true;
  const lower = t.toLowerCase();
  if (lower.includes('*') || lower.includes('?')) {
    if (lower.includes('admin') || lower.includes('sudo') || lower.includes('root') || lower.includes('secret') || lower.includes('credential') || lower.includes('policy')) return true;
  }
  if (/^(admin|sudo|root)(:|$)/i.test(lower)) return true;
  return false;
}

export interface ToolNarrowResult {
  tools: string[];
  removedTools: string[];
}

export function narrowToolsForRole(
  declaredTools: readonly string[] | undefined,
  options: AgentProfilePolicyOptions = {},
): ToolNarrowResult {
  if (!declaredTools) return { tools: [], removedTools: [] };
  const ceiling = options.baseAllowedTools
    ?? options.allowedTools
    ?? options.roleBaseTools
    ?? options.rolePolicy?.baseAllowedTools
    ?? (options.role ? DEFAULT_ROLE_BASE_TOOLS[options.role] : undefined);

  const tools: string[] = [];
  const removedTools: string[] = [];
  const pushUnique = (name: string): void => {
    if (!tools.includes(name)) tools.push(name);
  };

  for (const entry of declaredTools) {
    if (typeof entry !== 'string' || isDangerousToolPattern(entry)) {
      removedTools.push(String(entry));
      continue;
    }
    const pattern = entry.trim();
    if (ceiling) {
      const matches = ceiling.filter((baseTool) => (pattern.includes('*') || pattern.includes('?') ? globMatches(pattern, baseTool) : baseTool === pattern));
      if (matches.length === 0) removedTools.push(entry);
      for (const m of matches) {
        if (isDangerousToolPattern(m) && /admin|sudo|root/i.test(m)) {
          removedTools.push(entry);
          continue;
        }
        pushUnique(m);
      }
    } else {
      pushUnique(pattern);
    }
  }

  return { tools, removedTools };
}

export function loadAgentProfile(filePath: string, options: AgentProfilePolicyOptions | readonly string[] = {}): LoadedAgentProfile {
  if (typeof filePath !== 'string' || filePath.includes('\0')) {
    throw new AgentProfileError('Profile file path must be a non-empty string without NUL', 'PROFILE_INVALID_PATH');
  }
  const abs = path.resolve(filePath);
  let real: string;
  try {
    real = fs.realpathSync(abs);
  } catch {
    throw new AgentProfileError(`Profile file not found: ${filePath}`, 'PROFILE_NOT_FOUND');
  }
  const opts: AgentProfilePolicyOptions = Array.isArray(options) ? { baseAllowedTools: options } : (options as AgentProfilePolicyOptions);
  const text = fs.readFileSync(real, 'utf8');
  const { data, format } = parseAgentProfileText(text, real);
  const narrowed = narrowToolsForRole(data.tools, opts);

  return {
    name: data.name,
    description: data.description,
    instructions: data.instructions,
    ...(data.modelRole !== undefined ? { modelRole: data.modelRole } : {}),
    ...(data.thinking !== undefined ? { thinking: data.thinking } : {}),
    ...(data.outputSchema !== undefined ? { outputSchema: data.outputSchema } : {}),
    ...(data.tools !== undefined || opts.baseAllowedTools !== undefined || opts.role !== undefined ? { tools: narrowed.tools } : {}),
    allowedTools: narrowed.tools,
    rawTools: data.tools ?? [],
    removedTools: narrowed.removedTools,
    rolePolicyApplied: true,
    sourcePath: real,
    format,
  };
}

export function composeRolePolicyFromProfile(profile: Pick<LoadedAgentProfile, 'name' | 'instructions' | 'tools' | 'rawTools' | 'removedTools' | 'modelRole' | 'thinking' | 'outputSchema'>): {
  name: string;
  systemPromptAppend: string;
  allowedTools: string[];
  modelRole?: string;
  thinkingLevel?: string;
  outputSchema?: Record<string, unknown> | string;
} {
  return {
    name: profile.name,
    systemPromptAppend: profile.instructions,
    allowedTools: [...profile.tools ?? profile.rawTools].filter((t) => !isDangerousToolPattern(t)),
    ...(profile.modelRole !== undefined ? { modelRole: profile.modelRole } : {}),
    ...(profile.thinking !== undefined ? { thinkingLevel: profile.thinking } : {}),
    ...(profile.outputSchema !== undefined ? { outputSchema: profile.outputSchema } : {}),
  };
}
