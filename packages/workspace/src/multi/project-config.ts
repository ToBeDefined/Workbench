import fs from 'node:fs';
import path from 'node:path';
import { ZodError } from 'zod';
import {
  ProjectWorkspaceSpecSchema,
  RepoEntrySchema,
  type ProjectWorkspaceSpec,
} from '@wb/contracts/workspace';
import {
  PoolSelectorSchema,
  BootstrapSpecSchema,
  type PoolSelector,
  type BootstrapSpec,
} from '@wb/contracts/pool';
import { discoverWorkspaceTopology, scanGitRepos } from './repo-inventory.js';

export const WORKBENCH_CONFIG_FILENAME = '.workbench.yml';
export const LEGACY_CONFIG_FILENAMES = ['workbench.yaml', 'workbench.project.yaml'] as const;

export const ALLOWED_CONFIG_TOP_KEYS = new Set([
  'projectKey',
  'workspaceRoot',
  'topology',
  'isolationPolicy',
  'includeBaselineChanges',
  'repos',
  'pool',
  'bootstrap',
  'build',
  'profile',
]);

export type ProjectConfigSpec = ProjectWorkspaceSpec & {
  pool?: PoolSelector;
  bootstrap?: BootstrapSpec;
  profile?: Record<string, unknown>;
  build?: Record<string, unknown>;
};

export interface LoadedProjectConfig {
  spec: ProjectConfigSpec;
  source: 'file' | 'detected';
}

export class ProjectConfigError extends Error {
  readonly code = 'INVALID_INPUT';
  readonly domainCode = 'INVALID_INPUT';
  readonly reasonCode: string;
  readonly issues?: Array<{ path: string; message: string }>;

  constructor(reasonCode: string, message: string, issues?: Array<{ path: string; message: string }>) {
    super(message);
    this.name = 'ProjectConfigError';
    this.reasonCode = reasonCode;
    if (issues !== undefined) this.issues = issues;
  }
}

function isPlainObject(v: unknown): v is Record<string, unknown> {
  return v !== null && typeof v === 'object' && !Array.isArray(v);
}

// ---------------------------------------------------------------------------
// Minimal safe YAML subset parser (block maps/sequences + flow {} [] + quoted strings)
// No external dependency. Tabs in indentation rejected; comments stripped outside quotes.
// ---------------------------------------------------------------------------

interface YLine {
  indent: number;
  text: string;
  lineNo: number;
}

function stripYamlComment(line: string): string {
  let quote: "'" | '"' | null = null;
  for (let i = 0; i < line.length; i++) {
    const ch = line[i]!;
    if (quote === "'") {
      if (ch === "'") {
        if (line[i + 1] === "'") i++;
        else quote = null;
      }
    } else if (quote === '"') {
      if (ch === '\\') i++;
      else if (ch === '"') quote = null;
    } else {
      if (ch === "'" || ch === '"') quote = ch;
      else if (ch === '#' && (i === 0 || line[i - 1] === ' ' || line[i - 1] === '\t')) return line.slice(0, i);
    }
  }
  return line;
}

function preprocessYaml(text: string): YLine[] {
  const out: YLine[] = [];
  const rawLines = text.split(/\r?\n/);
  for (let idx = 0; idx < rawLines.length; idx++) {
    const raw = rawLines[idx]!;
    const leading = /^[ \t]*/.exec(raw)![0];
    if (leading.includes('\t')) {
      throw new ProjectConfigError('yaml_tab_indent', `YAML line ${idx + 1} uses tab indentation (use spaces)`);
    }
    const stripped = stripYamlComment(raw.slice(leading.length)).trimEnd();
    if (stripped.trim() === '') continue;
    const trimmed = stripped.trim();
    if (trimmed === '---' || trimmed === '...') continue;
    out.push({ indent: leading.length, text: stripped, lineNo: idx + 1 });
  }
  return out;
}

function findColonOutsideQuotes(text: string): number {
  let quote: "'" | '"' | null = null;
  for (let i = 0; i < text.length; i++) {
    const ch = text[i]!;
    if (quote === "'") {
      if (ch === "'") {
        if (text[i + 1] === "'") i++;
        else quote = null;
      }
    } else if (quote === '"') {
      if (ch === '\\') i++;
      else if (ch === '"') quote = null;
    } else {
      if (ch === "'" || ch === '"') quote = ch;
      else if (ch === ':') {
        // Mapping colon must be followed by space/end (or flow parser handles inner braces)
        if (i + 1 === text.length || text[i + 1] === ' ' || text[i + 1] === '\t') return i;
      }
    }
  }
  return -1;
}

function convertBareScalar(token: string): unknown {
  const t = token.trim();
  if (t === 'null' || t === '~' || t === '') return null;
  if (t === 'true') return true;
  if (t === 'false') return false;
  if (/^-?(0|[1-9]\d*)$/.test(t)) return Number(t);
  if (/^-?(0|[1-9]\d*)\.[0-9]+$/.test(t)) return Number(t);
  return t;
}

class FlowReader {
  private pos = 0;
  constructor(private readonly text: string, private readonly lineNo: number) {}

  private skipWs(): void {
    while (this.pos < this.text.length && /\s/.test(this.text[this.pos]!)) this.pos++;
  }

  private err(msg: string): ProjectConfigError {
    return new ProjectConfigError('yaml_flow_syntax', `YAML flow syntax error at line ${this.lineNo} (pos ${this.pos}): ${msg}`, undefined);
  }

  parseDocument(): unknown {
    const v = this.parseValue();
    this.skipWs();
    if (this.pos !== this.text.length) throw this.err(`unexpected trailing characters "${this.text.slice(this.pos)}"`);
    return v;
  }

  private parseKey(): string {
    this.skipWs();
    const ch = this.text[this.pos]!;
    if (ch === '"' || ch === "'") {
      const v = this.readQuoted() as string;
      return v;
    }
    const start = this.pos;
    while (this.pos < this.text.length && this.text[this.pos] !== ':' && this.text[this.pos] !== ',' && this.text[this.pos] !== '}' ) this.pos++;
    const k = this.text.slice(start, this.pos).trim();
    if (!k) throw this.err('empty flow key');
    return k;
  }

  private readQuoted(): string {
    const q = this.text[this.pos] as '"' | "'";
    if (q === '"') {
      const start = this.pos;
      this.pos++;
      while (this.pos < this.text.length) {
        if (this.text[this.pos] === '\\') { this.pos += 2; continue; }
        if (this.text[this.pos] === '"') {
          this.pos++;
          const raw = this.text.slice(start, this.pos);
          try { return JSON.parse(raw) as string; } catch { throw this.err(`invalid double-quoted string ${raw}`); }
        }
        this.pos++;
      }
      throw this.err('unterminated double-quoted string');
    }
    // single quote
    this.pos++;
    let out = '';
    while (this.pos < this.text.length) {
      const ch = this.text[this.pos]!;
      if (ch === "'") {
        if (this.text[this.pos + 1] === "'") { out += "'"; this.pos += 2; continue; }
        this.pos++;
        return out;
      }
      out += ch;
      this.pos++;
    }
    throw this.err('unterminated single-quoted string');
  }

  private parseValue(): unknown {
    this.skipWs();
    const ch = this.text[this.pos];
    if (ch === '{') {
      this.pos++;
      const obj: Record<string, unknown> = {};
      for (;;) {
        this.skipWs();
        if (this.text[this.pos] === '}') { this.pos++; return obj; }
        if (this.pos >= this.text.length) throw this.err('unclosed {');
        const k = this.parseKey();
        this.skipWs();
        if (this.text[this.pos] !== ':') throw this.err('expected : after flow key');
        this.pos++;
        obj[k] = this.parseValue();
        this.skipWs();
        if (this.text[this.pos] === ',') { this.pos++; continue; }
        if (this.text[this.pos] === '}') { this.pos++; return obj; }
        throw this.err('expected , or } in flow mapping');
      }
    }
    if (ch === '[') {
      this.pos++;
      const arr: unknown[] = [];
      for (;;) {
        this.skipWs();
        if (this.text[this.pos] === ']') { this.pos++; return arr; }
        if (this.pos >= this.text.length) throw this.err('unclosed [');
        arr.push(this.parseValue());
        this.skipWs();
        if (this.text[this.pos] === ',') { this.pos++; continue; }
        if (this.text[this.pos] === ']') { this.pos++; return arr; }
        throw this.err('expected , or ] in flow sequence');
      }
    }
    if (ch === '"' || ch === "'") return this.readQuoted();
    const start = this.pos;
    while (this.pos < this.text.length && ![',', ']', '}'].includes(this.text[this.pos]!)) this.pos++;
    const token = this.text.slice(start, this.pos).trim();
    return convertBareScalar(token);
  }
}

function parseScalarOrFlow(raw: string, lineNo: number): unknown {
  const s = raw.trim();
  if (s.startsWith('{') || s.startsWith('[')) {
    try { return new FlowReader(s, lineNo).parseDocument(); } catch (err) {
      if (err instanceof ProjectConfigError) throw err;
      throw new ProjectConfigError('yaml_flow_syntax', `Flow parse failed at line ${lineNo}: ${(err as Error).message}`);
    }
  }
  if (s.startsWith('"')) {
    try {
      const v: unknown = JSON.parse(s);
      if (typeof v !== 'string') throw new Error('not string');
      return v;
    } catch {
      throw new ProjectConfigError('yaml_quote_syntax', `Invalid double-quoted YAML string at line ${lineNo}: ${s}`);
    }
  }
  if (s.startsWith("'")) {
    if (!s.endsWith("'") || s.length < 2) throw new ProjectConfigError('yaml_quote_syntax', `Unterminated single-quoted string at line ${lineNo}`);
    return s.slice(1, -1).replace(/''/g, "'");
  }
  return convertBareScalar(s);
}

class BlockParser {
  constructor(private readonly lines: YLine[]) {}

  parseDocument(): unknown {
    if (this.lines.length === 0) return {};
    const [value, next] = this.parseNode(0);
    if (next < this.lines.length) {
      const leftover = this.lines[next]!;
      throw new ProjectConfigError('yaml_parse_error', `Unparsed YAML content at line ${leftover.lineNo}: ${leftover.text}`);
    }
    return value;
  }

  private parseNode(index: number): [unknown, number] {
    const line = this.lines[index];
    if (!line) return [null, index];
    if (this.isSeqLine(line.text)) return this.parseSequence(index, line.indent);
    return this.parseMapping(index, line.indent);
  }

  private isSeqLine(text: string): boolean {
    return text === '-' || text.startsWith('- ');
  }

  private parseKeyToken(rawKey: string, lineNo: number): string {
    const k = rawKey.trim();
    if (!k) throw new ProjectConfigError('yaml_parse_error', `Empty mapping key at line ${lineNo}`);
    if (k.startsWith('"') || k.startsWith("'")) {
      const v = parseScalarOrFlow(k, lineNo);
      if (typeof v !== 'string') throw new ProjectConfigError('yaml_parse_error', `Non-string mapping key at line ${lineNo}`);
      return v;
    }
    return k;
  }

  private parseKeyValuePairInto(obj: Record<string, unknown>, text: string, lineNo: number): [key: string, rest: string] {
    const colon = findColonOutsideQuotes(text);
    if (colon < 0) throw new ProjectConfigError('yaml_parse_error', `Expected mapping "key: value" at line ${lineNo}: ${text}`);
    const key = this.parseKeyToken(text.slice(0, colon), lineNo);
    if (Object.prototype.hasOwnProperty.call(obj, key)) {
      throw new ProjectConfigError('yaml_duplicate_key', `Duplicate YAML key "${key}" at line ${lineNo}`);
    }
    const rest = text.slice(colon + 1).trim();
    return [key, rest];
  }

  private parseChildOrNull(obj: Record<string, unknown>, key: string, rest: string, parentIndent: number, nextIndex: number, lineNo: number): number {
    if (rest === '|' || rest === '|-' || rest === '>') {
      const collected: string[] = [];
      let idx = nextIndex;
      while (idx < this.lines.length && this.lines[idx]!.indent > parentIndent) {
        collected.push(this.lines[idx]!.text);
        idx++;
      }
      obj[key] = rest === '>' ? collected.join(' ') : collected.join('\n') + (rest === '|-' ? '' : '\n');
      return idx;
    }
    if (rest !== '') {
      obj[key] = parseScalarOrFlow(rest, lineNo);
      return nextIndex;
    }
    const nxt = this.lines[nextIndex];
    if (nxt && (nxt.indent > parentIndent || (nxt.indent === parentIndent && this.isSeqLine(nxt.text)))) {
      const [val, after] = this.parseNode(nextIndex);
      obj[key] = val;
      return after;
    }
    obj[key] = null;
    return nextIndex;
  }

  private parseMapping(startIndex: number, indent: number): [Record<string, unknown>, number] {
    const obj: Record<string, unknown> = {};
    return this.continueMapping(obj, startIndex, indent);
  }

  private continueMapping(obj: Record<string, unknown>, startIndex: number, indent: number): [Record<string, unknown>, number] {
    let idx = startIndex;
    while (idx < this.lines.length) {
      const line = this.lines[idx]!;
      if (line.indent < indent) break;
      if (line.indent > indent) {
        throw new ProjectConfigError('yaml_parse_error', `Unexpected indentation at line ${line.lineNo} (expected indent ${indent}, got ${line.indent})`);
      }
      if (this.isSeqLine(line.text)) break;
      const [key, rest] = this.parseKeyValuePairInto(obj, line.text, line.lineNo);
      idx = this.parseChildOrNull(obj, key, rest, indent, idx + 1, line.lineNo);
    }
    return [obj, idx];
  }

  private parseSequence(startIndex: number, indent: number): [unknown[], number] {
    const arr: unknown[] = [];
    let idx = startIndex;
    while (idx < this.lines.length) {
      const line = this.lines[idx]!;
      if (line.indent < indent) break;
      if (line.indent !== indent || !this.isSeqLine(line.text)) break;

      const afterDash = line.text.slice(1);
      const leadingSpaces = afterDash.length - afterDash.trimStart().length;
      const itemText = afterDash.trim();
      const itemColumnIndent = line.indent + 1 + leadingSpaces;
      idx++;

      if (itemText === '') {
        const nxt = this.lines[idx];
        if (nxt && nxt.indent > indent) {
          const [v, after] = this.parseNode(idx);
          arr.push(v);
          idx = after;
        } else {
          arr.push(null);
        }
        continue;
      }

      if (itemText.startsWith('{') || itemText.startsWith('[') || itemText.startsWith('"') || itemText.startsWith("'")) {
        arr.push(parseScalarOrFlow(itemText, line.lineNo));
        continue;
      }

      if (findColonOutsideQuotes(itemText) >= 0) {
        const obj: Record<string, unknown> = {};
        const [key, rest] = this.parseKeyValuePairInto(obj, itemText, line.lineNo);
        let afterItemFirst = this.parseChildOrNull(obj, key, rest, itemColumnIndent, idx, line.lineNo);
        const [merged, afterRest] = this.continueMapping(obj, afterItemFirst, itemColumnIndent);
        arr.push(merged);
        idx = afterRest;
        continue;
      }

      arr.push(parseScalarOrFlow(itemText, line.lineNo));
    }
    return [arr, idx];
  }
}

export function parseWorkbenchYaml(text: string): Record<string, unknown> {
  const parsed = new BlockParser(preprocessYaml(text)).parseDocument();
  if (!isPlainObject(parsed)) {
    throw new ProjectConfigError('yaml_root_not_mapping', '.workbench.yml root must be a YAML mapping object');
  }
  return parsed;
}

// ---------------------------------------------------------------------------
// YAML emitter (double-quotes all strings via JSON.stringify so types round-trip losslessly)
// ---------------------------------------------------------------------------

function yamlKeyOut(k: string): string {
  return /^[A-Za-z_][A-Za-z0-9_.-]*$/.test(k) ? k : JSON.stringify(k);
}

function yamlScalarOut(v: unknown): string {
  if (v === null || v === undefined) return 'null';
  if (typeof v === 'string') return JSON.stringify(v);
  if (typeof v === 'number') {
    if (!Number.isFinite(v)) throw new ProjectConfigError('invalid_number', 'Cannot render non-finite number to YAML');
    return String(v);
  }
  if (typeof v === 'boolean') return v ? 'true' : 'false';
  throw new ProjectConfigError('unsupported_yaml_value', `Unsupported scalar value type ${typeof v} for YAML render`);
}

export function renderYamlValue(value: unknown, indent = 0): string {
  const pad = ' '.repeat(indent);
  if (isPlainObject(value)) {
    const entries = Object.entries(value).filter(([, v]) => v !== undefined);
    if (entries.length === 0) return `${pad}{}\n`;
    const lines: string[] = [];
    for (const [k, v] of entries) {
      if (isPlainObject(v)) {
        const keys = Object.keys(v).filter((kk) => (v as Record<string, unknown>)[kk] !== undefined);
        if (keys.length === 0) lines.push(`${pad}${yamlKeyOut(k)}: {}`);
        else {
          lines.push(`${pad}${yamlKeyOut(k)}:`);
          lines.push(renderYamlValue(v, indent + 2).trimEnd());
        }
      } else if (Array.isArray(v)) {
        if (v.length === 0) lines.push(`${pad}${yamlKeyOut(k)}: []`);
        else {
          lines.push(`${pad}${yamlKeyOut(k)}:`);
          lines.push(renderYamlValue(v, indent + 2).trimEnd());
        }
      } else {
        lines.push(`${pad}${yamlKeyOut(k)}: ${yamlScalarOut(v)}`);
      }
    }
    return lines.join('\n') + '\n';
  }
  if (Array.isArray(value)) {
    if (value.length === 0) return `${pad}[]\n`;
    const lines: string[] = [];
    for (const item of value) {
      if (isPlainObject(item) || Array.isArray(item)) {
        lines.push(`${pad}-`);
        lines.push(renderYamlValue(item, indent + 2).trimEnd());
      } else {
        lines.push(`${pad}- ${yamlScalarOut(item)}`);
      }
    }
    return lines.join('\n') + '\n';
  }
  return `${pad}${yamlScalarOut(value)}\n`;
}

// ---------------------------------------------------------------------------
// Strict schema validation & normalization
// ---------------------------------------------------------------------------

function wrapZodError(err: unknown, context: string): never {
  if (err instanceof ProjectConfigError) throw err;
  if (err instanceof ZodError) {
    const issues = err.issues.map((i) => ({ path: i.path.join('.') || '(root)', message: i.message }));
    throw new ProjectConfigError(
      'config_schema_invalid',
      `${context} failed schema validation: ${issues.map((i) => `${i.path}: ${i.message}`).join('; ')}`,
      issues,
    );
  }
  throw err;
}

export function validateCompleteConfigObject(raw: Record<string, unknown>): ProjectConfigSpec {
  if (!isPlainObject(raw)) throw new ProjectConfigError('config_root_not_mapping', 'Config root must be a mapping object');

  const unknownKeys = Object.keys(raw).filter((k) => !ALLOWED_CONFIG_TOP_KEYS.has(k));
  if (unknownKeys.length > 0) {
    throw new ProjectConfigError(
      'unknown_config_key',
      `.workbench.yml contains unknown top-level key(s): ${unknownKeys.join(', ')}. Allowed keys: ${[...ALLOWED_CONFIG_TOP_KEYS].join(', ')}`,
    );
  }

  let core: ProjectWorkspaceSpec;
  try {
    core = ProjectWorkspaceSpecSchema.parse({
      projectKey: raw.projectKey,
      workspaceRoot: raw.workspaceRoot,
      topology: raw.topology,
      isolationPolicy: raw.isolationPolicy ?? 'auto',
      repos: raw.repos,
      includeBaselineChanges: raw.includeBaselineChanges ?? true,
    });
  } catch (err) {
    wrapZodError(err, '.workbench.yml workspace spec');
  }

  let pool: PoolSelector | undefined;
  if (raw.pool !== undefined) {
    try { pool = PoolSelectorSchema.parse(raw.pool); } catch (err) { wrapZodError(err, '.workbench.yml pool'); }
  }

  let bootstrap: BootstrapSpec | undefined;
  if (raw.bootstrap !== undefined) {
    try { bootstrap = BootstrapSpecSchema.parse(raw.bootstrap); } catch (err) { wrapZodError(err, '.workbench.yml bootstrap'); }
  }

  let profile: Record<string, unknown> | undefined;
  if (raw.profile !== undefined) {
    if (!isPlainObject(raw.profile)) {
      throw new ProjectConfigError('profile_not_mapping', 'Top-level profile must be a YAML mapping object (M0 passes it through without deep validation)');
    }
    profile = structuredClone(raw.profile);
  }

  let build: Record<string, unknown> | undefined;
  if (raw.build !== undefined) {
    if (!isPlainObject(raw.build)) {
      throw new ProjectConfigError('build_not_mapping', 'Top-level build must be a mapping object');
    }
    build = structuredClone(raw.build);
  }

  return {
    ...core,
    ...(pool !== undefined ? { pool } : {}),
    ...(bootstrap !== undefined ? { bootstrap } : {}),
    ...(profile !== undefined ? { profile } : {}),
    ...(build !== undefined ? { build } : {}),
  };
}

const ORDERED_SPEC_KEYS = [
  'projectKey',
  'workspaceRoot',
  'topology',
  'isolationPolicy',
  'includeBaselineChanges',
  'repos',
  'pool',
  'bootstrap',
  'build',
  'profile',
] as const;

/** Serializes a validated .workbench.yml config (accepts spec directly or {spec}). Output round-trips with loadOrInitProjectConfig. */
export function renderProjectConfigYaml(config: ProjectConfigSpec | LoadedProjectConfig): string {
  const asObj = config as unknown as Record<string, unknown>;
  const specInput: Record<string, unknown> = isPlainObject(asObj.spec) ? asObj.spec : asObj;
  const validated = validateCompleteConfigObject(specInput);
  const ordered: Record<string, unknown> = {};
  for (const k of ORDERED_SPEC_KEYS) {
    if (validated[k as keyof ProjectConfigSpec] !== undefined) ordered[k] = validated[k as keyof ProjectConfigSpec];
  }
  return renderYamlValue(ordered, 0);
}

export async function loadOrInitProjectConfig(rootDir: string, explicitPath?: string): Promise<LoadedProjectConfig> {
  const absRoot = path.resolve(rootDir);

  if (explicitPath !== undefined) {
    const cfgPath = path.resolve(explicitPath);
    if (!fs.existsSync(cfgPath)) {
      throw new ProjectConfigError('config_file_missing', `Explicit project config file not found: ${cfgPath}`);
    }
    const raw = parseWorkbenchYaml(fs.readFileSync(cfgPath, 'utf8'));
    await fillConfigDefaults(raw, absRoot);
    return { spec: validateCompleteConfigObject(raw), source: 'file' };
  }

  // Legacy-name guard: never read two config files or silently read legacy workbench.yaml.
  for (const legacy of LEGACY_CONFIG_FILENAMES) {
    const legacyPath = path.join(absRoot, legacy);
    if (fs.existsSync(legacyPath)) {
      throw new ProjectConfigError(
        'legacy_config_filename',
        `Found legacy config file "${legacy}" in ${absRoot}. Rename/migrate it to "${WORKBENCH_CONFIG_FILENAME}" (only .workbench.yml is read; explicit config path can be passed to override).`,
      );
    }
  }

  const primaryPath = path.join(absRoot, WORKBENCH_CONFIG_FILENAME);
  if (fs.existsSync(primaryPath)) {
    const raw = parseWorkbenchYaml(fs.readFileSync(primaryPath, 'utf8'));
    await fillConfigDefaults(raw, absRoot);
    return { spec: validateCompleteConfigObject(raw), source: 'file' };
  }

  // Pure read-only detection (never writes .workbench.yml or touches mtimes)
  const topology = await discoverWorkspaceTopology(absRoot);
  const scanned = await scanGitRepos(absRoot);
  const repos = scanned.length > 0 ? scanned : [defaultRootRepoEntry(absRoot)];
  const spec = validateCompleteConfigObject({
    projectKey: path.basename(absRoot),
    workspaceRoot: absRoot,
    topology,
    isolationPolicy: 'auto',
    repos: repos.map((r) => RepoEntrySchema.parse(r)),
    includeBaselineChanges: true,
  });
  return { spec, source: 'detected' };
}

async function fillConfigDefaults(raw: Record<string, unknown>, absRoot: string): Promise<void> {
  if (raw.topology === undefined) raw.topology = await discoverWorkspaceTopology(absRoot);
  if (raw.repos === undefined) {
    const scanned = await scanGitRepos(absRoot);
    raw.repos = scanned.length > 0 ? scanned : [defaultRootRepoEntry(absRoot)];
  }
  if (raw.workspaceRoot === undefined) raw.workspaceRoot = absRoot;
  if (raw.projectKey === undefined) raw.projectKey = path.basename(absRoot);
}

function defaultRootRepoEntry(absRoot: string) {
  const base = path.basename(absRoot) || 'root';
  return {
    id: base,
    relPath: base,
    originalRoot: absRoot,
    defaultBranch: 'main',
  };
}
