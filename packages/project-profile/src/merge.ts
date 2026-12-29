import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import YAML from 'yaml';
import {
  ProjectWorkspaceSpecSchema,
  WorkspaceIsolationPolicySchema,
} from '@wb/contracts/workspace';
import type { ProjectWorkspaceSpec, WorkspaceIsolationPolicy } from '@wb/contracts/workspace';
import type { ProjectProfile } from '@wb/contracts/verification';
import { ProjectProfileSchema } from '@wb/contracts/verification';
import {
  WORKBENCH_REPO_CONFIG_NAME,
  parseProjectProfile,
  parseProjectProfilePartial,
  withProtectedDefaults,
} from './schema.js';

export interface ResolveProjectConfigInput {
  workspaceSpec: ProjectWorkspaceSpec | Record<string, unknown>;
  rawProfile?: unknown;
  localOverride?: unknown;
  projectKeyHash?: string;
  homeDir?: string;
}

export interface ResolvedProjectConfig {
  workspace: ProjectWorkspaceSpec;
  profile: ProjectProfile;
}

export class ProjectConfigSecurityError extends Error {
  readonly reasonCode: string;
  constructor(reasonCode: string, message: string) {
    super(message);
    this.name = 'ProjectConfigSecurityError';
    this.reasonCode = reasonCode;
  }
}

function isPlainObject(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

function deepMerge<T>(base: T, override: unknown): T {
  if (override === undefined) return structuredClone(base);
  if (isPlainObject(base) && isPlainObject(override)) {
    const out: Record<string, unknown> = { ...base };
    for (const [k, v] of Object.entries(override)) {
      if (v === undefined) continue;
      out[k] = k in base ? deepMerge(out[k], v) : structuredClone(v);
    }
    return out as T;
  }
  return structuredClone(override as T);
}

function deepFreeze<T>(v: T): T {
  if (v && typeof v === 'object' && !Object.isFrozen(v)) {
    for (const child of Object.values(v as Record<string, unknown>)) deepFreeze(child);
    Object.freeze(v);
  }
  return v;
}

function parseMaybeYaml(v: unknown): unknown {
  if (typeof v !== 'string') return v;
  try {
    return YAML.parse(v);
  } catch (e) {
    throw new ProjectConfigSecurityError('INVALID_YAML', `YAML parse failed: ${e instanceof Error ? e.message.split('\n')[0] : 'syntax error'}`);
  }
}

function pickWorkspaceFields(raw: Record<string, unknown>): Record<string, unknown> {
  const keys = ['projectKey', 'workspaceRoot', 'topology', 'isolationPolicy', 'repos', 'includeBaselineChanges'];
  const out: Record<string, unknown> = {};
  for (const k of keys) if (raw[k] !== undefined) out[k] = raw[k];
  return out;
}

function extractWorkspaceExtras(raw: Record<string, unknown>): Record<string, unknown> {
  const extra: Record<string, unknown> = {};
  for (const k of ['pool', 'bootstrap', 'build']) {
    if (raw[k] !== undefined) extra[k] = structuredClone(raw[k]);
  }
  return extra;
}

function unwrapProfileSection(rawProfile: unknown): unknown {
  const val = parseMaybeYaml(rawProfile);
  if (val === null || val === undefined) return {};
  if (isPlainObject(val) && isPlainObject(val.profile)) {
    const profileKeysPresent = ['version', 'ios', 'android', 'project', 'verification', 'safety'].some((k) => k in val);
    if (!profileKeysPresent) return val.profile;
  }
  return val;
}

export function localOverridePathFor(projectKeyHash: string, homeDir?: string): string {
  if (!/^[A-Za-z0-9_-]{1,128}$/.test(projectKeyHash)) {
    throw new ProjectConfigSecurityError('INVALID_PROJECT_KEY_HASH', 'projectKeyHash must match /^[A-Za-z0-9_-]+$/');
  }
  return path.join(homeDir ?? os.homedir(), '.workbench', 'projects', projectKeyHash, 'project.yaml');
}

function extractLocalOverride(input: ResolveProjectConfigInput): { profileRaw: unknown; workspaceRaw: Record<string, unknown> } {
  let raw: unknown = input.localOverride;

  if (raw === undefined && input.projectKeyHash !== undefined) {
    const p = localOverridePathFor(input.projectKeyHash, input.homeDir);
    if (fs.existsSync(p)) {
      const st = fs.statSync(p);
      if (st.isFile()) {
        if (process.platform !== 'win32' && (st.mode & 0o077) !== 0) {
          throw new ProjectConfigSecurityError('LOCAL_OVERRIDE_INSECURE_MODE', 'local project override file must have mode 0600');
        }
        raw = YAML.parse(fs.readFileSync(p, 'utf8'));
      }
    }
  } else if (typeof raw === 'string' && raw.trim() !== '' && !raw.includes('\n') && fs.existsSync(raw) && fs.statSync(raw).isFile()) {
    raw = YAML.parse(fs.readFileSync(raw, 'utf8'));
  } else {
    raw = parseMaybeYaml(raw);
  }

  if (raw === null || raw === undefined) return { profileRaw: {}, workspaceRaw: {} };
  if (!isPlainObject(raw)) throw new ProjectConfigSecurityError('INVALID_LOCAL_OVERRIDE', 'localOverride must be a mapping object');

  const workspaceRaw: Record<string, unknown> = {};
  if (raw.isolationPolicy !== undefined) workspaceRaw.isolationPolicy = raw.isolationPolicy;

  if (isPlainObject(raw.profile)) {
    return { profileRaw: raw.profile, workspaceRaw };
  }
  const profileCopy: Record<string, unknown> = { ...raw };
  delete profileCopy.isolationPolicy;
  delete profileCopy.pool;
  delete profileCopy.bootstrap;
  return { profileRaw: profileCopy, workspaceRaw };
}

export function resolveProjectConfig(input: ResolveProjectConfigInput): ResolvedProjectConfig {
  const wsRaw = input.workspaceSpec as Record<string, unknown>;
  const coreWs = ProjectWorkspaceSpecSchema.parse(pickWorkspaceFields(wsRaw));
  const extras = extractWorkspaceExtras(wsRaw);

  const repoProfileRaw = unwrapProfileSection(input.rawProfile);
  const repoPartial = parseProjectProfilePartial(repoProfileRaw);

  const local = extractLocalOverride(input);
  const localPartial = parseProjectProfilePartial(local.profileRaw);

  let effectiveIsolation = coreWs.isolationPolicy;
  if (local.workspaceRaw.isolationPolicy !== undefined) {
    const parsedPolicy = WorkspaceIsolationPolicySchema.safeParse(local.workspaceRaw.isolationPolicy);
    if (!parsedPolicy.success) {
      throw new ProjectConfigSecurityError('INVALID_ISOLATION_POLICY', 'override isolationPolicy is not a recognized workspace policy');
    }
    const candidate: WorkspaceIsolationPolicy = parsedPolicy.data;
    if (candidate === 'in-place-locked' && coreWs.isolationPolicy !== 'in-place-locked') {
      throw new ProjectConfigSecurityError(
        'IMPLICIT_IN_PLACE_FORBIDDEN',
        `local override cannot silently switch isolationPolicy from '${coreWs.isolationPolicy}' to 'in-place-locked'; it must be explicitly declared in the repo base layer`,
      );
    }
    effectiveIsolation = candidate;
  }

  const mergedProfileRaw = deepMerge<Record<string, unknown>>(repoPartial as Record<string, unknown>, localPartial);
  const parsedMerged = ProjectProfileSchema.parse(mergedProfileRaw);
  const profile = withProtectedDefaults(parsedMerged);

  const workspace = {
    ...extras,
    ...coreWs,
    isolationPolicy: effectiveIsolation,
  } as ProjectWorkspaceSpec;

  return {
    workspace: deepFreeze(workspace),
    profile: deepFreeze(profile),
  };
}

export function tryResolveProjectConfig(input: ResolveProjectConfigInput):
  | { ok: true; value: ResolvedProjectConfig }
  | { ok: false; reasonCode: string; message: string } {
  try {
    return { ok: true, value: resolveProjectConfig(input) };
  } catch (e) {
    const reasonCode = (e as { reasonCode?: string }).reasonCode ?? (e as { name?: string }).name ?? 'INVALID_PROFILE';
    return { ok: false, reasonCode, message: e instanceof Error ? e.message : String(e) };
  }
}

export interface RepoWorkbenchConfigDoc {
  path: string;
  raw: Record<string, unknown>;
  profileRaw: unknown;
  workspaceSpec: ProjectWorkspaceSpec;
  extras: Record<string, unknown>;
}

export function loadRepoWorkbenchConfig(repoRoot: string): RepoWorkbenchConfigDoc {
  const filePath = path.join(path.resolve(repoRoot), WORKBENCH_REPO_CONFIG_NAME);
  if (!fs.existsSync(filePath) || !fs.statSync(filePath).isFile()) {
    throw new ProjectConfigSecurityError('REPO_CONFIG_NOT_FOUND', `repository config ${WORKBENCH_REPO_CONFIG_NAME} not found in ${repoRoot}`);
  }
  const raw = YAML.parse(fs.readFileSync(filePath, 'utf8')) as unknown;
  if (!isPlainObject(raw)) throw new ProjectConfigSecurityError('INVALID_REPO_CONFIG', `${WORKBENCH_REPO_CONFIG_NAME} top-level must be a mapping`);
  const workspaceSpec = ProjectWorkspaceSpecSchema.parse(pickWorkspaceFields(raw));
  return {
    path: filePath,
    raw,
    profileRaw: raw.profile,
    workspaceSpec,
    extras: extractWorkspaceExtras(raw),
  };
}

export function tryLoadRepoWorkbenchConfig(repoRoot: string): RepoWorkbenchConfigDoc | null {
  try {
    return loadRepoWorkbenchConfig(repoRoot);
  } catch (e) {
    if ((e as { reasonCode?: string }).reasonCode === 'REPO_CONFIG_NOT_FOUND') return null;
    throw e;
  }
}

export function loadAndResolveRepoConfig(repoRoot: string, opts: { projectKeyHash?: string; localOverride?: unknown; homeDir?: string } = {}): ResolvedProjectConfig {
  const doc = loadRepoWorkbenchConfig(repoRoot);
  const ws = { ...doc.extras, ...doc.workspaceSpec } as ProjectWorkspaceSpec;
  return resolveProjectConfig({
    workspaceSpec: ws,
    rawProfile: doc.profileRaw,
    ...(opts.localOverride !== undefined ? { localOverride: opts.localOverride } : {}),
    ...(opts.projectKeyHash !== undefined ? { projectKeyHash: opts.projectKeyHash } : {}),
    ...(opts.homeDir !== undefined ? { homeDir: opts.homeDir } : {}),
  });
}

export interface ProjectInitDraft {
  targetPath: string;
  yamlText: string;
  existed: boolean;
  diffPreview: string;
  written: false;
}

function computeLineDiff(before: string, after: string): string {
  const a = before.length > 0 ? before.replace(/\n$/, '').split('\n') : [];
  const b = after.length > 0 ? after.replace(/\n$/, '').split('\n') : [];
  if (a.length > 500 || b.length > 500) {
    return `--- before (${a.length} lines)\n+++ after (${b.length} lines)\n`;
  }
  const n = a.length;
  const m = b.length;
  const dp: number[][] = Array.from({ length: n + 1 }, () => Array.from({ length: m + 1 }, () => 0));
  for (let i = n - 1; i >= 0; i--) {
    for (let j = m - 1; j >= 0; j--) {
      dp[i][j] = a[i] === b[j] ? dp[i + 1][j + 1] + 1 : Math.max(dp[i + 1][j], dp[i][j + 1]);
    }
  }
  const lines: string[] = [];
  let i = 0;
  let j = 0;
  while (i < n && j < m) {
    if (a[i] === b[j]) { lines.push('  ' + a[i]); i++; j++; }
    else if (dp[i + 1][j] >= dp[i][j + 1]) { lines.push('- ' + a[i]); i++; }
    else { lines.push('+ ' + b[j]); j++; }
  }
  while (i < n) lines.push('- ' + a[i++]);
  while (j < m) lines.push('+ ' + b[j++]);
  return lines.join('\n');
}

export function generateProjectInitDraft(opts: {
  repoRoot: string;
  targetPath?: string;
  suggestedProfile?: Partial<ProjectProfile>;
  existingText?: string;
}): ProjectInitDraft {
  const targetPath = path.resolve(opts.targetPath ?? path.join(opts.repoRoot, WORKBENCH_REPO_CONFIG_NAME));
  const existed = opts.existingText !== undefined ? true : fs.existsSync(targetPath);
  const existingText = opts.existingText !== undefined
    ? opts.existingText
    : existed
      ? fs.readFileSync(targetPath, 'utf8')
      : '';

  const baseDoc = existingText.trim() !== '' ? (YAML.parse(existingText) as Record<string, unknown> | null) ?? {} : {};
  const existingProfile = isPlainObject(baseDoc.profile) ? baseDoc.profile : {};
  const mergedProfile = ProjectProfileSchema.parse(deepMerge(opts.suggestedProfile ?? {}, existingProfile));
  const doc: Record<string, unknown> = { ...baseDoc, profile: withProtectedDefaults(mergedProfile) };
  const yamlText = YAML.stringify(doc, { indent: 2 });
  const diffPreview = computeLineDiff(existingText, yamlText);

  return { targetPath, yamlText, existed, diffPreview, written: false };
}

export function writeProjectInitDraft(draft: ProjectInitDraft, opts: { overwrite?: boolean } = {}): { written: true; path: string } {
  if (fs.existsSync(draft.targetPath) && !opts.overwrite) {
    throw new ProjectConfigSecurityError('REFUSE_OVERWRITE', `refusing to overwrite existing config at ${draft.targetPath} without explicit overwrite=true`);
  }
  fs.mkdirSync(path.dirname(draft.targetPath), { recursive: true, mode: 0o700 });
  const tmp = `${draft.targetPath}.${process.pid}.tmp`;
  fs.writeFileSync(tmp, draft.yamlText, { mode: 0o600 });
  fs.renameSync(tmp, draft.targetPath);
  try { fs.chmodSync(draft.targetPath, 0o600); } catch { /* best effort */ }
  return { written: true, path: draft.targetPath };
}

export function serializeProjectProfileYaml(profile: ProjectProfile): string {
  return YAML.stringify(withProtectedDefaults(parseProjectProfile(profile)), { indent: 2 });
}
