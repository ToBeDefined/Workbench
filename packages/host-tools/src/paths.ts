import fs from 'node:fs';
import path from 'node:path';

export interface StructuredRootSet {
  roots?: readonly string[];
  read?: readonly string[];
  write?: readonly string[];
  cwd?: string;
}

export type RootSetInput = readonly string[] | StructuredRootSet;

export interface PathGuardOptions {
  mode: 'read' | 'write';
  mustExist?: boolean;
  caseInsensitive?: boolean;
  allowRelativeTo?: string;
}

export type PathValidationResult =
  | { ok: true; resolvedPath: string; openPath: string; matchedRoot: string }
  | { ok: false; reasonCode: string; message: string };

export class HostPathError extends Error {
  readonly reasonCode: string;
  constructor(reasonCode: string, message: string) {
    super(message);
    this.name = 'HostPathError';
    this.reasonCode = reasonCode;
  }
}

export function defaultCaseInsensitiveFs(): boolean {
  return process.platform === 'darwin' || process.platform === 'win32';
}

function isErrno(err: unknown, code: string): boolean {
  return typeof err === 'object' && err !== null && (err as NodeJS.ErrnoException).code === code;
}

export function extractRootStrings(rootSet: RootSetInput, mode: 'read' | 'write'): string[] {
  if (Array.isArray(rootSet)) return rootSet.filter((r): r is string => typeof r === 'string' && r.length > 0);
  const obj = rootSet as StructuredRootSet;
  if (mode === 'write') {
    const w = obj.write ?? obj.roots ?? [];
    return w.filter((r): r is string => typeof r === 'string' && r.length > 0);
  }
  const r = obj.read ?? obj.write ?? obj.roots ?? [];
  return r.filter((x): x is string => typeof x === 'string' && x.length > 0);
}

export function sessionCwdOf(rootSet: RootSetInput): string | undefined {
  if (Array.isArray(rootSet)) return undefined;
  const cwd = (rootSet as StructuredRootSet).cwd;
  return typeof cwd === 'string' && cwd.length > 0 ? cwd : undefined;
}

/**
 * Resolves the nearest existing ancestor via realpath (resolving symlinks and canonical OS casing),
 * then re-attaches non-existent suffix components. Rejects broken symlinks and non-existent root.
 */
export function realpathWithMissingSuffix(targetPath: string, opts: { requireExisting?: boolean } = {}): string {
  const abs = path.resolve(targetPath);
  if (opts.requireExisting) {
    try {
      return fs.realpathSync.native(abs);
    } catch (err) {
      if (isErrno(err, 'ENOENT')) throw new HostPathError('path_not_found', `path does not exist: ${abs}`);
      throw new HostPathError('realpath_failed', `realpath failed for ${abs}: ${err instanceof Error ? err.message : String(err)}`);
    }
  }

  const missing: string[] = [];
  let cur = abs;
  for (;;) {
    let exists = false;
    try {
      fs.lstatSync(cur);
      exists = true;
    } catch (err) {
      if (!isErrno(err, 'ENOENT')) {
        throw new HostPathError('realpath_failed', `cannot stat ancestor '${cur}': ${err instanceof Error ? err.message : String(err)}`);
      }
    }

    if (exists) {
      let realBase: string;
      try {
        realBase = fs.realpathSync.native(cur);
      } catch (err) {
        if (isErrno(err, 'ENOENT')) {
          throw new HostPathError('broken_symlink', `broken symlink in path '${cur}' is not followed`);
        }
        throw new HostPathError('realpath_failed', `realpath failed for '${cur}': ${err instanceof Error ? err.message : String(err)}`);
      }
      return missing.length === 0 ? realBase : path.join(realBase, ...missing.reverse());
    }

    const parent = path.dirname(cur);
    if (parent === cur) {
      throw new HostPathError('realpath_failed', `no existing filesystem ancestor found for '${abs}'`);
    }
    missing.push(path.basename(cur));
    cur = parent;
  }
}

export function realRootsForMode(rootSet: RootSetInput, mode: 'read' | 'write'): string[] {
  const raw = extractRootStrings(rootSet, mode);
  const out = new Set<string>();
  for (const r of raw) {
    try {
      out.add(realpathWithMissingSuffix(path.resolve(r)));
    } catch {
      // Skip unresolvable configured roots rather than widening access
    }
  }
  return [...out];
}

/**
 * Component-level containment (never fooled by sibling prefix like `/root_evil` vs `/root`).
 */
export function isPathContainedWithin(childPath: string, rootPath: string, opts: { caseInsensitive?: boolean } = {}): boolean {
  const ci = opts.caseInsensitive ?? defaultCaseInsensitiveFs();
  const childAbs = path.resolve(childPath);
  const rootAbs = path.resolve(rootPath);
  const rel = ci
    ? path.relative(rootAbs.toLowerCase(), childAbs.toLowerCase())
    : path.relative(rootAbs, childAbs);
  return rel === '' || (rel !== '..' && !rel.startsWith(`..${path.sep}`) && !path.isAbsolute(rel));
}

export function validatePathInRoots(
  rawPath: unknown,
  rootSet: RootSetInput,
  options: PathGuardOptions,
): PathValidationResult {
  if (typeof rawPath !== 'string' || rawPath.length === 0 || rawPath.includes('\0')) {
    return { ok: false, reasonCode: 'invalid_target_path', message: 'path must be a non-empty string without NUL bytes' };
  }
  if (!path.isAbsolute(rawPath) && options.allowRelativeTo === undefined) {
    return { ok: false, reasonCode: 'path_must_be_absolute', message: `path must be absolute per ACP spec (got '${rawPath}')` };
  }

  const ci = options.caseInsensitive ?? defaultCaseInsensitiveFs();
  const absTarget = path.resolve(options.allowRelativeTo ?? '/', rawPath);
  const rawRoots = extractRootStrings(rootSet, options.mode).map((r) => path.resolve(r));

  if (rawRoots.length === 0) {
    return { ok: false, reasonCode: 'empty_root_set', message: `no allowed ${options.mode} roots configured for this session` };
  }

  // 1) Lexical containment after path.resolve (rejects `..` traversal and sibling-prefix escapes)
  if (!rawRoots.some((r) => isPathContainedWithin(absTarget, r, { caseInsensitive: ci }))) {
    return {
      ok: false,
      reasonCode: options.mode === 'write' ? 'path_outside_write_roots' : 'path_outside_read_roots',
      message: `path '${rawPath}' resolves outside allowed ${options.mode} roots`,
    };
  }

  if (options.mustExist) {
    try {
      fs.lstatSync(absTarget);
    } catch {
      return { ok: false, reasonCode: 'path_not_found', message: `target does not exist: ${absTarget}` };
    }
  }

  // 2) Realpath containment on nearest existing ancestor (rejects symlink escapes through parent dirs or leaf)
  let realTarget: string;
  try {
    realTarget = realpathWithMissingSuffix(absTarget);
  } catch (err) {
    return {
      ok: false,
      reasonCode: err instanceof HostPathError ? err.reasonCode : 'realpath_failed',
      message: err instanceof Error ? err.message : String(err),
    };
  }

  const realRoots = realRootsForMode(rootSet, options.mode);
  const matchedRoot = realRoots.find((r) => isPathContainedWithin(realTarget, r, { caseInsensitive: ci }));
  if (!matchedRoot) {
    return {
      ok: false,
      reasonCode: options.mode === 'write' ? 'path_outside_write_roots' : 'path_outside_read_roots',
      message: `resolved path '${realTarget}' escapes allowed ${options.mode} roots (symlink escape rejected)`,
    };
  }

  return { ok: true, resolvedPath: realTarget, openPath: absTarget, matchedRoot };
}

export const resolvePathInRootSet = validatePathInRoots;
