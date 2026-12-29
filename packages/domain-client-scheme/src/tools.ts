import fs from 'node:fs';
import path from 'node:path';
import { execFile } from 'node:child_process';
import { z } from 'zod';

export const MAX_SCHEME_URL_LENGTH = 2048;
export const DEFAULT_DATASET_MAX_AGE_MS = 7 * 24 * 60 * 60 * 1000;
export const HARD_BLOCKED_SCHEME_PROTOCOLS = new Set(['tel', 'facetime', 'sms', 'mailto']);
export const SCHEME_QUERY_MAX_LIMIT = 50;

export const SchemeSearchArgsSchema = z.object({
  query: z.string().min(1).max(200),
  limit: z.number().int().min(1).max(SCHEME_QUERY_MAX_LIMIT).optional(),
}).strict();

export const SchemeBuildArgsSchema = z.object({
  schemeId: z.union([z.number().int().positive(), z.string().min(1).max(64)]),
  params: z.record(z.string(), z.union([z.string().max(2048), z.number(), z.boolean()])).optional(),
}).strict();

export const OpenSchemeArgsSchema = z.object({
  url: z.string().min(1).max(8192),
  leaseBinding: z.unknown().optional(),
}).strict();

export interface ClientSchemePackConfig {
  datasetPath?: string | undefined;
  maxDatasetAgeMs?: number | undefined;
  maxAgeMs?: number | undefined;
  allowedSchemePrefixes?: string[] | undefined;
  allowedSchemes?: string[] | undefined;
  schemeWhitelist?: string[] | undefined;
  blockedSchemes?: string[] | undefined;
  blockedSchemeKeywords?: string[] | undefined;
  schemeBlacklist?: string[] | undefined;
  blacklist?: string[] | undefined;
  baguetteBin?: string | undefined;
  deviceSet?: string | undefined;
  expectedTaskId?: string | undefined;
  [key: string]: unknown;
}

export interface BaguetteRunResult {
  exitCode: number;
  stdout: string;
  stderr: string;
}

export type RunBaguetteFn = (args: string[], options: { timeoutMs: number; udid: string }) => Promise<BaguetteRunResult>;

export interface SchemeToolDeps {
  runBaguette?: RunBaguetteFn | undefined;
  nowMs?: (() => number) | undefined;
  verifyLease?:
    | ((leaseBinding: unknown, context: { taskId?: string | undefined; config: ClientSchemePackConfig }) =>
        | { ok: true; udid: string; leaseId?: string | undefined; taskId?: string | undefined }
        | { ok: false; code: string; error: string }
        | null
        | undefined
        | Promise<{ ok: true; udid: string; leaseId?: string | undefined; taskId?: string | undefined } | { ok: false; code: string; error: string } | null | undefined>)
    | undefined;
  logger?: { info?: (msg: string, meta?: Record<string, unknown>) => void; warn?: (msg: string, meta?: Record<string, unknown>) => void } | undefined;
}

export interface IndexItem {
  id: number | string;
  number?: number | string | undefined;
  name: string;
  link: string;
  business?: string | undefined;
  sub_business?: string | undefined;
  note?: string | undefined;
  status_label?: string | undefined;
  status_type?: number | undefined;
  link_type_label?: string | undefined;
  application?: string[] | undefined;
  arg_names?: string[] | undefined;
  arg_text?: string | undefined;
  [key: string]: unknown;
}

export interface SchemeArgDoc {
  name: string;
  placement?: string | undefined;
  required?: boolean | undefined;
  description?: string | undefined;
  arg_type_label?: string | undefined;
  isHex?: boolean | undefined;
  enum?: Array<{ value: string | number; description?: string }> | undefined;
  [key: string]: unknown;
}

export interface DetailItem {
  id: number | string;
  number?: number | string | undefined;
  name: string;
  link: string;
  recipe?: {
    template?: string | undefined;
    scheme?: string | undefined;
    path_template?: string | undefined;
    query_template?: string | undefined;
    fragment_template?: string | undefined;
    path_slots?: string[] | undefined;
    query_keys?: Array<{ key: string; example?: string; kind?: string }> | undefined;
    args?: SchemeArgDoc[] | undefined;
    [key: string]: unknown;
  } | undefined;
  [key: string]: unknown;
}

export interface DatasetFreshness {
  fetchedAt: string | null;
  fetchedAtMs: number | null;
  ageMs: number | null;
  maxAgeMs: number;
  stale: boolean;
  warning?: string | undefined;
  warnings: string[];
}

export interface LoadedDataset {
  dir: string;
  index: IndexItem[];
  details: Map<string, DetailItem>;
  freshness: DatasetFreshness;
}

function datasetDirCandidates(datasetPath: string): string[] {
  const abs = path.resolve(datasetPath);
  const out: string[] = [];
  try {
    if (fs.existsSync(abs) && fs.statSync(abs).isFile()) {
      out.push(path.dirname(abs));
    } else if (fs.existsSync(abs) && fs.statSync(abs).isDirectory()) {
      out.push(abs);
      out.push(path.join(abs, 'scheme-data'));
      out.push(path.join(abs, 'assets', 'scheme-data'));
    } else {
      out.push(path.dirname(abs));
    }
  } catch {
    out.push(path.dirname(abs));
  }
  return out;
}

function resolveDatasetDir(datasetPath: string): string | null {
  for (const dir of datasetDirCandidates(datasetPath)) {
    if (fs.existsSync(path.join(dir, 'schemes-index.json'))) return dir;
  }
  return null;
}

export function readDatasetFreshness(datasetPath: string | undefined, nowMs: number, maxAgeMs = DEFAULT_DATASET_MAX_AGE_MS): DatasetFreshness {
  if (!datasetPath) {
    return {
      fetchedAt: null,
      fetchedAtMs: null,
      ageMs: null,
      maxAgeMs,
      stale: false,
      warnings: [],
    };
  }
  const dir = resolveDatasetDir(datasetPath);
  const metaPath = dir
    ? path.join(dir, 'META.json')
    : (datasetPath.endsWith('.json') && path.basename(datasetPath) === 'META.json' ? path.resolve(datasetPath) : path.join(path.dirname(path.resolve(datasetPath)), 'META.json'));

  let fetchedAt: string | null = null;
  try {
    if (fs.existsSync(metaPath)) {
      const meta = JSON.parse(fs.readFileSync(metaPath, 'utf8')) as { fetched_at?: unknown };
      if (typeof meta.fetched_at === 'string' && meta.fetched_at.length > 0) fetchedAt = meta.fetched_at;
    }
  } catch {
    fetchedAt = null;
  }

  const fetchedAtMs = fetchedAt !== null ? Date.parse(fetchedAt) : Number.NaN;
  const warnings: string[] = [];
  if (!Number.isFinite(fetchedAtMs)) {
    warnings.push(`Scheme dataset META fetched_at is missing or invalid at ${metaPath}`);
    return { fetchedAt, fetchedAtMs: null, ageMs: null, maxAgeMs, stale: true, warning: warnings[0], warnings };
  }
  const ageMs = Math.max(0, nowMs - fetchedAtMs);
  const stale = ageMs > maxAgeMs;
  if (stale) {
    warnings.push(`Scheme dataset is stale: fetched_at=${fetchedAt} (age ${Math.round(ageMs / 3600_000)}h exceeds max ${Math.round(maxAgeMs / 3600_000)}h); consider client-scheme-sync`);
  }
  return {
    fetchedAt,
    fetchedAtMs,
    ageMs,
    maxAgeMs,
    stale,
    ...(warnings[0] !== undefined ? { warning: warnings[0] } : {}),
    warnings,
  };
}

export function loadSchemeDataset(datasetPath: string | undefined, nowMs = Date.now()): LoadedDataset | { error: string; code: string } {
  if (!datasetPath || typeof datasetPath !== 'string' || datasetPath.trim() === '') {
    return { error: 'client-scheme datasetPath is not configured; set config.datasetPath to the local scheme-data directory', code: 'DATASET_NOT_CONFIGURED' };
  }
  const dir = resolveDatasetDir(datasetPath);
  if (!dir) {
    return { error: `client-scheme dataset index not found under ${datasetPath}`, code: 'DATASET_NOT_FOUND' };
  }
  try {
    const idxRaw = JSON.parse(fs.readFileSync(path.join(dir, 'schemes-index.json'), 'utf8')) as unknown;
    let itemsRaw: unknown[] = [];
    if (Array.isArray(idxRaw)) itemsRaw = idxRaw;
    else if (idxRaw && typeof idxRaw === 'object') {
      const rec = idxRaw as Record<string, unknown>;
      if (Array.isArray(rec.items)) itemsRaw = rec.items;
      else if (Array.isArray(rec.schemes)) itemsRaw = rec.schemes;
      else if (Array.isArray(rec.data)) itemsRaw = rec.data;
    }
    const index = itemsRaw.filter((x): x is IndexItem => Boolean(x) && typeof x === 'object' && (typeof (x as IndexItem).link === 'string' || typeof (x as IndexItem).name === 'string'))
      .map((x) => ({ ...x, id: x.id ?? x.number ?? 0, name: String(x.name ?? ''), link: String(x.link ?? '') }));

    const details = new Map<string, DetailItem>();
    const detailsPath = path.join(dir, 'schemes-details.json');
    if (fs.existsSync(detailsPath)) {
      const detRaw = JSON.parse(fs.readFileSync(detailsPath, 'utf8')) as unknown;
      let detItems: unknown[] = [];
      if (Array.isArray(detRaw)) detItems = detRaw;
      else if (detRaw && typeof detRaw === 'object') {
        const rec = detRaw as Record<string, unknown>;
        if (Array.isArray(rec.items)) detItems = rec.items;
        else if (Array.isArray(rec.schemes)) detItems = rec.schemes;
      }
      for (const d of detItems) {
        if (d && typeof d === 'object') {
          const det = d as DetailItem;
          details.set(String(det.id), det);
          if (det.number !== undefined) details.set(`num:${String(det.number)}`, det);
        }
      }
    }
    const maxAgeMs = DEFAULT_DATASET_MAX_AGE_MS;
    return { dir, index, details, freshness: readDatasetFreshness(dir, nowMs, maxAgeMs) };
  } catch (err) {
    return { error: `Failed to load scheme dataset: ${err instanceof Error ? err.message : String(err)}`, code: 'DATASET_READ_ERROR' };
  }
}

function compactText(s: string): string {
  return s.toLowerCase().replace(/[\s\-_：:，,。.、（）()【】]+/g, '').split('[').join('').split(']').join('');
}

function stripIntentPrefixes(query: string): string {
  let s = query.trim();
  s = s.replace(/^(?:请帮我|帮我|麻烦|请|我想|我要|能不能|可以帮我)?\s*(?:打开|跳转(?:到)?|进入|切换到|查看|前往|启动|跳转到)/, '');
  s = s.replace(/(?:这个)?(?:页面|链接)$/, (m) => (m === '链接' ? '' : m));
  return s.trim();
}

function isSubsequence(needle: string, haystack: string): boolean {
  if (!needle) return false;
  let idx = 0;
  for (const ch of haystack) {
    if (ch === needle[idx]) idx += 1;
    if (idx >= needle.length) return true;
  }
  return false;
}

function scoreItem(item: IndexItem, query: string): number {
  const q = query.trim().toLowerCase();
  const core = stripIntentPrefixes(query).toLowerCase();
  const cq = compactText(q);
  const cCore = compactText(core);
  const name = String(item.name ?? '').toLowerCase();
  const cName = compactText(name);
  const link = String(item.link ?? '').toLowerCase();
  const biz = `${item.business ?? ''} ${item.sub_business ?? ''}`.toLowerCase();
  const extra = `${item.arg_text ?? ''} ${item.note ?? ''} ${(item.arg_names ?? []).join(' ')}`.toLowerCase();

  let score = 0;
  if (name === q || (core && name === core)) score += 1000;
  if (cName === cq || (cCore && cName === cCore)) score += 800;
  if (cName.includes(cq) && cq.length > 0) score += 320 - Math.min(80, cName.length - cq.length);
  if (cCore && cCore !== cq && cName.includes(cCore)) score += 260 - Math.min(60, cName.length - cCore.length);
  if (link.includes(q) || (core && link.includes(core))) score += 180;

  const tokens = [...new Set([q, core, ...q.split(/\s+/).filter(Boolean), ...core.split(/\s+/).filter(Boolean)].filter((t) => t.length > 0))];
  for (const t of tokens) {
    const ct = compactText(t);
    if (ct.length >= 2 && cName.includes(ct)) score += 60;
    if (ct.length >= 2 && compactText(biz).includes(ct)) score += 20;
    if (ct.length >= 2 && compactText(extra).includes(ct)) score += 12;
  }

  // Concept unit coverage: latin words + CJK bigrams, plus subsequence match for compact queries.
  const units: string[] = [];
  for (const m of cCore.matchAll(/[a-z0-9]+|[一-鿿]+/g)) {
    const tok = m[0];
    if (/^[a-z0-9]+$/.test(tok)) {
      units.push(tok);
    } else if (tok.length === 1) {
      units.push(tok);
    } else {
      for (let i = 0; i < tok.length - 1; i += 1) units.push(tok.slice(i, i + 2));
    }
  }
  if (units.length > 0) {
    const hitUnits = units.filter((u) => cName.includes(u));
    if (hitUnits.length > 0) {
      score += Math.round(40 + 140 * (hitUnits.length / units.length));
    }
  }
  if (cCore.length >= 2 && isSubsequence(cCore, cName)) {
    score += 90;
  }

  const status = String(item.status_label ?? '');
  if (status.includes('废弃') || status.includes('下线') || status.includes('停用')) score -= 400;
  return score;
}

export function runSchemeSearch(config: ClientSchemePackConfig, rawArgs: unknown, deps: SchemeToolDeps = {}): Record<string, unknown> {
  const parsed = SchemeSearchArgsSchema.safeParse(rawArgs);
  if (!parsed.success) {
    return { ok: false, code: 'INVALID_ARGUMENTS', error: parsed.error.issues.map((i) => `${i.path.join('.')}: ${i.message}`).join('; '), candidates: [], results: [] };
  }
  const nowMs = deps.nowMs ? deps.nowMs() : Date.now();
  const maxAge = Number(config.maxDatasetAgeMs ?? config.maxAgeMs ?? DEFAULT_DATASET_MAX_AGE_MS);
  const loaded = loadSchemeDataset(config.datasetPath, nowMs);
  if ('error' in loaded) {
    return {
      ok: false,
      code: loaded.code,
      configured: false,
      error: loaded.error,
      candidates: [],
      results: [],
      warnings: [loaded.error],
    };
  }
  const freshness = readDatasetFreshness(loaded.dir, nowMs, Number.isFinite(maxAge) && maxAge > 0 ? maxAge : DEFAULT_DATASET_MAX_AGE_MS);
  const limit = parsed.data.limit ?? 10;

  const scored = loaded.index
    .map((item) => ({ item, score: scoreItem(item, parsed.data.query) }))
    .filter((s) => s.score > 0)
    .sort((a, b) => (b.score - a.score) || (Number(a.item.id) - Number(b.item.id)))
    .slice(0, limit);

  const candidates = scored.map(({ item, score }) => {
    const detail = loaded.details.get(String(item.id));
    const recipe = detail?.recipe;
    const args = (recipe?.args ?? []).map((a) => ({
      name: a.name,
      required: Boolean(a.required),
      placement: a.placement ?? 'query',
      description: a.description ?? '',
      ...(a.enum && a.enum.length > 0 ? { enum: a.enum } : {}),
    }));
    return {
      id: item.id,
      schemeId: item.id,
      name: item.name,
      link: item.link,
      schemeUrl: item.link,
      template: recipe?.template ?? item.link,
      business: item.business ?? '',
      statusLabel: item.status_label ?? '',
      deprecated: String(item.status_label ?? '').includes('废弃'),
      argNames: item.arg_names ?? args.map((a) => a.name),
      argDocs: args,
      score,
    };
  });

  return {
    ok: true,
    query: parsed.data.query,
    count: candidates.length,
    candidates,
    results: candidates,
    fetchedAt: freshness.fetchedAt,
    datasetStale: freshness.stale,
    ...(freshness.warning !== undefined ? { warning: freshness.warning, warnings: freshness.warnings } : {}),
    riskLevel: 'A0',
    riskClass: 'low',
  };
}

function isHexParam(arg: SchemeArgDoc): boolean {
  return Boolean(arg.isHex || (arg as { is_hex?: boolean }).is_hex || arg.hex);
}

export function runSchemeBuild(config: ClientSchemePackConfig, rawArgs: unknown, deps: SchemeToolDeps = {}): Record<string, unknown> {
  const parsed = SchemeBuildArgsSchema.safeParse(rawArgs);
  if (!parsed.success) {
    return { ok: false, code: 'INVALID_ARGUMENTS', error: parsed.error.issues.map((i) => `${i.path.join('.')}: ${i.message}`).join('; ') };
  }
  const nowMs = deps.nowMs ? deps.nowMs() : Date.now();
  const loaded = loadSchemeDataset(config.datasetPath, nowMs);
  if ('error' in loaded) {
    return { ok: false, code: loaded.code, configured: false, error: loaded.error, warnings: [loaded.error] };
  }
  const { schemeId, params } = parsed.data;
  const idStr = String(schemeId).trim();
  const detail = loaded.details.get(idStr) ?? loaded.details.get(`num:${idStr}`);
  const indexItem = loaded.index.find((it) => String(it.id) === idStr || String(it.number ?? '') === idStr);
  if (!detail && !indexItem) {
    return { ok: false, code: 'SCHEME_NOT_FOUND', schemeId, error: `Scheme id not found in local dataset: ${schemeId}` };
  }

  const recipe = detail?.recipe;
  const template = String(recipe?.template ?? detail?.link ?? indexItem?.link ?? '');
  if (!template) {
    return { ok: false, code: 'SCHEME_TEMPLATE_MISSING', schemeId, error: `Scheme ${schemeId} has no template/link` };
  }

  const args: SchemeArgDoc[] = recipe?.args ? [...recipe.args] : [];
  const knownNames = new Set(args.map((a) => a.name));
  for (const qk of recipe?.query_keys ?? []) {
    if (!knownNames.has(qk.key)) {
      args.push({ name: qk.key, placement: 'query', required: false, description: '', ...(qk.example !== undefined ? { example: qk.example } : {}) } as SchemeArgDoc);
      knownNames.add(qk.key);
    }
  }

  const inputParams: Record<string, string | number | boolean> = params ? { ...params } : {};
  const missingRequired: string[] = [];
  const warnings: string[] = [];
  const finalParams: Record<string, string> = {};

  const orderedNames: string[] = [];
  for (const a of args) if (!orderedNames.includes(a.name)) orderedNames.push(a.name);
  for (const k of Object.keys(inputParams)) if (!orderedNames.includes(k)) orderedNames.push(k);

  let pathPart = template.split('?')[0].split('#')[0];
  const hashIdx = template.indexOf('#');
  const fragment = hashIdx >= 0 ? template.slice(hashIdx + 1) : '';

  for (const name of orderedNames) {
    const arg = args.find((a) => a.name === name);
    const rawVal = inputParams[name];
    if (rawVal === undefined) {
      if (arg?.required === true) missingRequired.push(name);
      continue;
    }
    const strVal = String(rawVal);
    if (arg?.enum && arg.enum.length > 0) {
      const allowed = arg.enum.map((e) => String(e.value));
      if (!allowed.includes(strVal)) {
        warnings.push(`Param ${name} value '${strVal}' is not in documented enum values [${allowed.join(', ')}]`);
      }
    }
    if (arg && isHexParam(arg)) {
      const alreadyHex = /^[0-9a-fA-F]*$/.test(strVal) && strVal.length % 2 === 0 && strVal.length > 0;
      finalParams[name] = alreadyHex ? strVal.toLowerCase() : Buffer.from(strVal, 'utf8').toString('hex');
    } else {
      finalParams[name] = strVal;
    }
  }

  // Replace path slot placeholders {slot} or :slot if provided in params.
  pathPart = pathPart.replace(/\{([A-Za-z0-9_]+)\}/g, (whole, slot: string) => {
    if (finalParams[slot] !== undefined) {
      const v = finalParams[slot];
      delete finalParams[slot];
      return encodeURIComponent(v);
    }
    return whole;
  });

  const queryOrder = (recipe?.query_keys ?? []).map((q) => q.key).filter((k) => finalParams[k] !== undefined);
  for (const k of Object.keys(finalParams)) {
    if (!queryOrder.includes(k)) queryOrder.push(k);
  }
  const qs = queryOrder.map((k) => `${encodeURIComponent(k)}=${encodeURIComponent(finalParams[k])}`).join('&');
  let url = qs ? `${pathPart}?${qs}` : pathPart;
  if (fragment) url += `#${fragment}`;

  if (url.length > MAX_SCHEME_URL_LENGTH) {
    return { ok: false, code: 'SCHEME_URL_TOO_LONG', error: `Built scheme URL length ${url.length} exceeds ${MAX_SCHEME_URL_LENGTH}` };
  }

  const freshness = readDatasetFreshness(loaded.dir, nowMs, Number(config.maxDatasetAgeMs ?? config.maxAgeMs ?? DEFAULT_DATASET_MAX_AGE_MS));
  if (freshness.warning) warnings.push(freshness.warning);

  const paramDocs = args.map((a) => ({
    name: a.name,
    required: Boolean(a.required),
    placement: a.placement ?? 'query',
    description: a.description ?? '',
    ...(a.enum && a.enum.length > 0 ? { enum: a.enum } : {}),
  }));

  return {
    ok: true,
    schemeId: detail?.id ?? indexItem?.id ?? schemeId,
    id: detail?.id ?? indexItem?.id ?? schemeId,
    name: detail?.name ?? indexItem?.name ?? '',
    template,
    url,
    schemeUrl: url,
    params: finalParams,
    filledParams: finalParams,
    paramList: paramDocs,
    args: paramDocs,
    missingRequired,
    warnings,
    ...(warnings[0] !== undefined ? { warning: warnings[0] } : {}),
    ...(freshness.fetchedAt !== null ? { fetchedAt: freshness.fetchedAt } : {}),
    riskLevel: 'A0',
    riskClass: 'low',
  };
}

export function redactUrlQueryTokens(url: string): string {
  try {
    const qIdx = url.indexOf('?');
    if (qIdx < 0) return url;
    const hashIdx = url.indexOf('#', qIdx);
    const query = url.slice(qIdx + 1, hashIdx >= 0 ? hashIdx : undefined);
    const frag = hashIdx >= 0 ? url.slice(hashIdx) : '';
    const masked = query.split('&').map((pair) => {
      const eq = pair.indexOf('=');
      if (eq <= 0) return pair;
      const k = decodeURIComponentSafe(pair.slice(0, eq)).toLowerCase();
      if (/token|secret|password|passwd|cookie|session|ticket|auth|sign|key/.test(k)) {
        return `${pair.slice(0, eq + 1)}%3Credacted%3E`;
      }
      return pair;
    }).join('&');
    return `${url.slice(0, qIdx)}?${masked}${frag}`;
  } catch {
    return url.slice(0, 128) + '…';
  }
}

function decodeURIComponentSafe(s: string): string {
  try {
    return decodeURIComponent(s);
  } catch {
    return s;
  }
}

export interface UrlPolicyDecision {
  ok: boolean;
  code?: string | undefined;
  error?: string | undefined;
  scheme?: string | undefined;
}

export function validateSchemeUrlPolicy(rawUrl: unknown, config: ClientSchemePackConfig): UrlPolicyDecision {
  if (typeof rawUrl !== 'string' || rawUrl.length === 0) {
    return { ok: false, code: 'INVALID_URL', error: 'url must be a non-empty string' };
  }
  if (rawUrl.length > MAX_SCHEME_URL_LENGTH) {
    return { ok: false, code: 'URL_TOO_LONG', error: `url length ${rawUrl.length} exceeds max ${MAX_SCHEME_URL_LENGTH}` };
  }
  for (const ch of rawUrl) {
    const code = ch.charCodeAt(0);
    if (code <= 31 || code === 127 || ch.trim() === '') {
      return { ok: false, code: 'INVALID_URL', error: 'url must not contain whitespace or control characters' };
    }
  }
  const m = /^([a-zA-Z][a-zA-Z0-9+.-]*):/.exec(rawUrl);
  if (!m) {
    return { ok: false, code: 'INVALID_URL_SCHEME', error: 'url must start with a valid scheme protocol like myapp://' };
  }
  const proto = m[1].toLowerCase();

  if (HARD_BLOCKED_SCHEME_PROTOCOLS.has(proto)) {
    return { ok: false, code: 'POLICY_DENIED', scheme: proto, error: `Scheme '${proto}:' is hard-blocked by device deep-link policy` };
  }

  // Payment / trading scheme keyword checks on protocol name and configured blacklist keywords.
  const protocolPaymentTrade = /(?:pay|payment|wallet|cashier|checkout|trade|trading|alipay|unionpay)/i.test(proto);
  if (protocolPaymentTrade) {
    return { ok: false, code: 'POLICY_DENIED', scheme: proto, error: `Payment/trading related scheme '${proto}:' is blocked by policy` };
  }

  // Invalid percent-encoding sequences check (stray % not followed by two hex digits).
  if (/%(?![0-9a-fA-F]{2})/.test(rawUrl)) {
    return { ok: false, code: 'INVALID_URL_ENCODING', scheme: proto, error: 'url contains invalid percent-encoding sequence' };
  }

  const lowerUrl = rawUrl.toLowerCase();
  const userBlocked: string[] = [
    ...(config.blockedSchemes ?? []),
    ...(config.schemeBlacklist ?? []),
    ...(config.blacklist ?? []),
  ].map((s) => String(s).trim().toLowerCase()).filter(Boolean);
  for (const b of userBlocked) {
    const normalizedB = b.endsWith('://') ? b.slice(0, -3) : b.endsWith(':') ? b.slice(0, -1) : b;
    if (proto === normalizedB || proto.startsWith(normalizedB + '.') || lowerUrl.includes(b)) {
      return { ok: false, code: 'POLICY_DENIED', scheme: proto, error: `Scheme matches configured blacklist entry '${b}'` };
    }
  }

  const extraKeywords = (config.blockedSchemeKeywords ?? []).map((k) => k.trim().toLowerCase()).filter(Boolean);
  for (const kw of extraKeywords) {
    if (proto.includes(kw) || lowerUrl.includes(kw)) {
      return { ok: false, code: 'POLICY_DENIED', scheme: proto, error: `Scheme matches blocked keyword '${kw}'` };
    }
  }

  const whitelist = config.allowedSchemePrefixes ?? config.allowedSchemes ?? config.schemeWhitelist;
  if (Array.isArray(whitelist) && whitelist.length > 0) {
    const allowed = whitelist.map((w) => String(w).trim().replace(/:$/, '').replace(/:\/\/$/, '').toLowerCase()).filter(Boolean);
    if (!allowed.includes(proto)) {
      return { ok: false, code: 'POLICY_DENIED', scheme: proto, error: `Scheme '${proto}:' is not in configured scheme whitelist [${allowed.join(', ')}]` };
    }
  }

  return { ok: true, scheme: proto };
}

export interface LeaseCheckResult {
  ok: boolean;
  code?: string | undefined;
  error?: string | undefined;
  udid?: string | undefined;
  leaseId?: string | undefined;
  taskId?: string | undefined;
}

export function defaultValidateLeaseBinding(leaseBinding: unknown, config: ClientSchemePackConfig, nowMs: number, callCtx?: { taskId?: string | undefined }): LeaseCheckResult {
  if (!leaseBinding || typeof leaseBinding !== 'object') {
    return { ok: false, code: 'LEASE_REQUIRED', error: 'open_scheme_on_simulator requires a current task-owned simulator leaseBinding' };
  }
  const lb = leaseBinding as Record<string, unknown>;
  const nested = (lb.lease && typeof lb.lease === 'object' ? lb.lease as Record<string, unknown> : undefined);
  const statusRaw = String(lb.status ?? lb.state ?? nested?.status ?? '').toLowerCase();
  if (statusRaw === 'released' || statusRaw === 'expired' || statusRaw === 'revoked' || statusRaw === 'closed' || statusRaw === 'invalid') {
    return { ok: false, code: 'LEASE_INACTIVE', error: `Simulator lease is no longer active (status=${statusRaw})` };
  }
  if (lb.valid === false || lb.active === false || lb.released === true || lb.expired === true) {
    return { ok: false, code: 'LEASE_INACTIVE', error: 'Simulator leaseBinding is marked inactive/expired/released' };
  }
  const expiresAtRaw = lb.expiresAt ?? lb.expires_at ?? nested?.expiresAt;
  if (expiresAtRaw !== undefined && expiresAtRaw !== null) {
    const expMs = typeof expiresAtRaw === 'number' ? expiresAtRaw : Date.parse(String(expiresAtRaw));
    if (Number.isFinite(expMs) && expMs <= nowMs) {
      return { ok: false, code: 'LEASE_EXPIRED', error: 'Simulator lease has expired' };
    }
  }
  const udidRaw = lb.udid ?? lb.nativeId ?? lb.deviceNativeId ?? lb.deviceUdid ?? nested?.udid ?? nested?.nativeId;
  if (typeof udidRaw !== 'string' || udidRaw.trim().length === 0 || udidRaw.includes(' ') || udidRaw.includes('\0')) {
    return { ok: false, code: 'INVALID_LEASE', error: 'leaseBinding must include a simulator udid/nativeId' };
  }
  const taskId = (typeof lb.taskId === 'string' && lb.taskId) || (typeof nested?.taskId === 'string' && nested.taskId) || undefined;
  if (config.expectedTaskId && taskId !== config.expectedTaskId) {
    return { ok: false, code: 'LEASE_TASK_MISMATCH', error: `Lease taskId ${String(taskId)} does not match expected task ${config.expectedTaskId}` };
  }
  const ctxTaskId = callCtx?.taskId;
  if (ctxTaskId && taskId && ctxTaskId !== taskId) {
    return { ok: false, code: 'LEASE_TASK_MISMATCH', error: `Lease belongs to task ${taskId}, not current task ${ctxTaskId}` };
  }
  const leaseIdRaw = lb.leaseId ?? lb.id ?? nested?.leaseId ?? nested?.id;
  return {
    ok: true,
    udid: udidRaw.trim(),
    ...(typeof leaseIdRaw === 'string' || typeof leaseIdRaw === 'number' ? { leaseId: String(leaseIdRaw) } : {}),
    ...(taskId ? { taskId } : {}),
  };
}

function defaultRunBaguette(baguetteBin: string): RunBaguetteFn {
  return (args, opts) =>
    new Promise<BaguetteRunResult>((resolve) => {
      execFile(
        baguetteBin,
        args,
        {
          encoding: 'utf8',
          timeout: opts.timeoutMs,
          maxBuffer: 8 * 1024 * 1024,
          shell: false,
          env: { ...process.env },
        },
        (error, stdout, stderr) => {
          const code = error ? (typeof error.code === 'number' ? error.code : 1) : 0;
          resolve({ exitCode: code, stdout: String(stdout ?? ''), stderr: String(stderr ?? '') });
        },
      );
    });
}

export async function runOpenSchemeOnSimulator(
  config: ClientSchemePackConfig,
  rawArgs: unknown,
  deps: SchemeToolDeps = {},
  callCtx?: { taskId?: string | undefined; callerTaskId?: string | undefined },
): Promise<Record<string, unknown>> {
  const parsed = OpenSchemeArgsSchema.safeParse(rawArgs);
  if (!parsed.success) {
    return { ok: false, code: 'INVALID_ARGUMENTS', error: parsed.error.issues.map((i) => `${i.path.join('.')}: ${i.message}`).join('; ') };
  }
  const nowMs = deps.nowMs ? deps.nowMs() : Date.now();
  const url = parsed.data.url;

  const urlPolicy = validateSchemeUrlPolicy(url, config);
  if (!urlPolicy.ok) {
    return {
      ok: false,
      code: urlPolicy.code ?? 'POLICY_DENIED',
      denied: true,
      policyDenied: urlPolicy.code === 'POLICY_DENIED',
      error: urlPolicy.error,
      url: redactUrlQueryTokens(url),
    };
  }

  const ctxTaskId = callCtx?.taskId ?? callCtx?.callerTaskId;
  let lease: LeaseCheckResult;
  if (deps.verifyLease) {
    const custom = await deps.verifyLease(parsed.data.leaseBinding, { taskId: ctxTaskId ?? config.expectedTaskId, config });
    if (!custom) lease = { ok: false, code: 'LEASE_REQUIRED', error: 'leaseBinding not recognized as current active lease' };
    else if (custom.ok) lease = { ok: true, udid: custom.udid, ...(custom.leaseId !== undefined ? { leaseId: custom.leaseId } : {}), ...(custom.taskId !== undefined ? { taskId: custom.taskId } : {}) };
    else lease = { ok: false, code: custom.code, error: custom.error };
  } else {
    lease = defaultValidateLeaseBinding(parsed.data.leaseBinding, config, nowMs, ctxTaskId !== undefined ? { taskId: ctxTaskId } : {});
  }
  if (!lease.ok || !lease.udid) {
    return { ok: false, code: lease.code ?? 'LEASE_REQUIRED', error: lease.error ?? 'Valid simulator leaseBinding required', leaseRequired: true };
  }

  const udid = lease.udid;
  const runBaguette = deps.runBaguette ?? defaultRunBaguette(config.baguetteBin ?? 'baguette');
  const safeUrlForLog = redactUrlQueryTokens(url);
  deps.logger?.info?.(`open_scheme_on_simulator opening ${safeUrlForLog} on leased simulator ${udid}`, { udid, url: safeUrlForLog });

  const openArgs = ['openurl', '--udid', udid, ...(config.deviceSet ? ['--device-set', String(config.deviceSet)] : []), url];
  const openRes = await runBaguette(openArgs, { timeoutMs: 15_000, udid });
  if (openRes.exitCode !== 0) {
    return {
      ok: false,
      code: 'BAGUETTE_OPENURL_FAILED',
      opened: false,
      error: `baguette openurl failed (exit ${openRes.exitCode}): ${openRes.stderr.slice(0, 400)}`,
      url: safeUrlForLog,
      udid,
    };
  }

  // Acceptance: automatically run describe-ui once after opening deep link to return current page summary.
  let uiSummary = '';
  let describeUiError: string | undefined;
  let uiParsed: unknown;
  try {
    const descArgs = ['describe-ui', '--udid', udid, '--short', ...(config.deviceSet ? ['--device-set', String(config.deviceSet)] : [])];
    const descRes = await runBaguette(descArgs, { timeoutMs: 15_000, udid });
    if (descRes.exitCode === 0) {
      uiSummary = descRes.stdout.slice(0, 16 * 1024);
      try {
        uiParsed = JSON.parse(descRes.stdout);
      } catch {
        uiParsed = undefined;
      }
    } else {
      describeUiError = `describe-ui failed (exit ${descRes.exitCode}): ${descRes.stderr.slice(0, 300)}`;
    }
  } catch (err) {
    describeUiError = err instanceof Error ? err.message : String(err);
  }

  return {
    ok: true,
    opened: true,
    url: safeUrlForLog,
    openedUrlRedacted: safeUrlForLog,
    udid,
    ...(lease.leaseId !== undefined ? { leaseId: lease.leaseId } : {}),
    describeUiTriggered: true,
    uiSummary,
    ...(uiParsed !== undefined ? { ui: uiParsed } : {}),
    ...(describeUiError !== undefined ? { describeUiError } : {}),
    riskLevel: 'A2',
    riskClass: 'medium',
  };
}

export const schemeSearchToolSpec = {
  name: 'scheme_search',
  description: 'Read-only search of the local client-scheme dataset (Chinese/English description -> candidate schemes and parameter docs). Risk A0 read-only.',
  inputSchema: {
    type: 'object',
    properties: { query: { type: 'string' }, limit: { type: 'number', minimum: 1, maximum: SCHEME_QUERY_MAX_LIMIT } },
    required: ['query'],
    additionalProperties: false,
  },
  riskClass: 'low',
  policyRiskLevel: 'A0',
} as const;

export const schemeBuildToolSpec = {
  name: 'scheme_build',
  description: 'Build a scheme URL string and parameter checklist from a local scheme id and params without opening any device. Risk A0 read-only.',
  inputSchema: {
    type: 'object',
    properties: { schemeId: { oneOf: [{ type: 'number' }, { type: 'string' }] }, params: { type: 'object' } },
    required: ['schemeId'],
    additionalProperties: false,
  },
  riskClass: 'low',
  policyRiskLevel: 'A0',
} as const;

export const openSchemeOnSimulatorToolSpec = {
  name: 'open_scheme_on_simulator',
  description: 'Open a deep link on the simulator device held by the current task lease (scheme whitelist enforced, tel/facetime/sms/mailto/pay blocked), then run describe-ui. Risk A2 device operation.',
  inputSchema: {
    type: 'object',
    properties: { url: { type: 'string', maxLength: MAX_SCHEME_URL_LENGTH }, leaseBinding: { type: 'object' } },
    required: ['url', 'leaseBinding'],
    additionalProperties: false,
  },
  riskClass: 'medium',
  policyRiskLevel: 'A2',
} as const;
