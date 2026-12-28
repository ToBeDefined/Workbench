import fs from 'node:fs';
import path from 'node:path';

export interface PathCheckOptions {
  mustExist?: boolean;
  allowWrite?: boolean;
  baseCwd?: string;
}

export interface PathCheckResult {
  ok: boolean;
  allowed: boolean;
  target: string;
  resolvedPath: string;
  reasonCode?: string;
  reason?: string;
}

const ALWAYS_PROTECTED_SUBSTRINGS = [
  `${path.sep}.git${path.sep}hooks`,
  `${path.sep}.ssh${path.sep}`,
  `${path.sep}.gnupg${path.sep}`,
];

const SECRET_FILE_BASENAMES = new Set([
  'id_rsa', 'id_ed25519', 'id_ecdsa', 'id_dsa',
  'credentials', '.npmrc', '.netrc', 'keychain-db',
]);

const WRITE_PROTECTED_RELS = [
  '.git/config',
  '.git/HEAD',
  '.mcp.json',
  '.claude/settings.json',
  '.claude/settings.local.json',
  '.omp/settings.json',
];

function fail(target: string, resolvedPath: string, reasonCode: string, reason: string): PathCheckResult {
  return { ok: false, allowed: false, target, resolvedPath, reasonCode, reason };
}

export function realpathWithMissingSuffix(targetPath: string, baseCwd?: string): string {
  const abs = path.resolve(baseCwd ?? process.cwd(), targetPath);
  const missing: string[] = [];
  let cur = abs;
  while (true) {
    if (fs.existsSync(cur)) {
      const realBase = fs.realpathSync.native(cur);
      if (missing.length === 0) return realBase;
      return path.join(realBase, ...missing.reverse());
    }
    const parent = path.dirname(cur);
    if (parent === cur) break;
    missing.push(path.basename(cur));
    cur = parent;
  }
  return abs;
}

export function isPathContainedWithin(childPath: string, rootPath: string): boolean {
  const rel = path.relative(rootPath, childPath);
  return rel === '' || (!rel.startsWith('..') && !path.isAbsolute(rel));
}

function isProtectedPath(resolvedPath: string, allowWrite: boolean): { protected: boolean; reasonCode?: string; reason?: string } {
  for (const sub of ALWAYS_PROTECTED_SUBSTRINGS) {
    if (resolvedPath.includes(sub)) {
      return { protected: true, reasonCode: 'protected_git_hooks_or_secret_dir', reason: `path touches protected directory (${sub})` };
    }
  }
  const base = path.basename(resolvedPath);
  if (SECRET_FILE_BASENAMES.has(base) || /\.pem$|\.p12$|\.key$/i.test(base)) {
    return { protected: true, reasonCode: 'protected_credential_file', reason: `credential file '${base}' access denied` };
  }
  // Check relative to nearest .git parent if inside a repo
  const parts = resolvedPath.split(path.sep);
  const gitIdx = parts.lastIndexOf('.git');
  if (gitIdx !== -1) {
    const relToGitDir = parts.slice(gitIdx).join('/');
    if (relToGitDir.startsWith('.git/hooks') || (allowWrite && (relToGitDir === '.git/config' || relToGitDir === '.git/HEAD'))) {
      return { protected: true, reasonCode: 'protected_git_internal', reason: `protected git path ${relToGitDir}` };
    }
  }
  if (allowWrite) {
    for (const wp of WRITE_PROTECTED_RELS) {
      if (resolvedPath.endsWith(`${path.sep}${wp.split('/').join(path.sep)}`)) {
        return { protected: true, reasonCode: 'protected_agent_or_git_config', reason: `write to protected config '${wp}' denied` };
      }
    }
    if (base === '.env' || base.startsWith('.env.')) {
      return { protected: true, reasonCode: 'protected_env_file', reason: `write to dotenv file '${base}' denied` };
    }
  }
  return { protected: false };
}

export function checkPathInRoots(target: string, roots: string[], options: PathCheckOptions = {}): PathCheckResult {
  const mustExist = options.mustExist ?? false;
  const allowWrite = options.allowWrite ?? false;

  if (!target || typeof target !== 'string' || target.includes('\0')) {
    return fail(String(target), String(target), 'invalid_target_path', 'target path empty or contains NUL');
  }

  let resolvedTarget: string;
  try {
    if (mustExist && !fs.existsSync(path.resolve(options.baseCwd ?? process.cwd(), target))) {
      const fallback = realpathWithMissingSuffix(target, options.baseCwd);
      return fail(target, fallback, 'path_not_found', `target does not exist: ${target}`);
    }
    resolvedTarget = realpathWithMissingSuffix(target, options.baseCwd);
  } catch (e) {
    return fail(target, target, 'realpath_failed', `realpath resolution failed: ${e instanceof Error ? e.message : String(e)}`);
  }

  if (roots.length === 0) {
    const prot0 = isProtectedPath(resolvedTarget, allowWrite);
    if (prot0.protected) return fail(target, resolvedTarget, prot0.reasonCode!, prot0.reason!);
    return fail(target, resolvedTarget, 'empty_roots', 'no allowed roots configured');
  }

  const realRoots: string[] = [];
  for (const r of roots) {
    if (!r) continue;
    try {
      realRoots.push(realpathWithMissingSuffix(r, options.baseCwd));
    } catch {
      realRoots.push(path.resolve(options.baseCwd ?? process.cwd(), r));
    }
  }

  if (!realRoots.some((r) => isPathContainedWithin(resolvedTarget, r))) {
    return fail(target, resolvedTarget, allowWrite ? 'path_outside_write_roots' : 'path_outside_read_roots', `resolved path escapes allowed roots: ${resolvedTarget}`);
  }

  const prot = isProtectedPath(resolvedTarget, allowWrite);
  if (prot.protected) {
    return fail(target, resolvedTarget, prot.reasonCode!, prot.reason!);
  }

  return { ok: true, allowed: true, target, resolvedPath: resolvedTarget };
}

export function isPathAllowedInRoots(target: string, roots: string[], options: PathCheckOptions = {}): boolean {
  return checkPathInRoots(target, roots, options).ok;
}

export function matchProtectedWriteTarget(
  target: string,
  baseCwd: string | undefined,
  protectedPaths: readonly string[],
): { protected: boolean; matched?: string } {
  if (!target || protectedPaths.length === 0) return { protected: false };
  const base = baseCwd ?? process.cwd();
  let resolved: string;
  try {
    resolved = path.resolve(base, target);
  } catch {
    return { protected: false };
  }
  for (const raw of protectedPaths) {
    if (!raw || typeof raw !== 'string') continue;
    const normRule = raw.replace(/\/+$/, '');
    if (!normRule) continue;
    if (normRule.includes('*')) {
      const relPosix = path.relative(base, resolved).split(path.sep).join('/');
      const re = globPatternToRegExp(normRule.replace(/^\.\//, ''));
      if (re.test(relPosix) || re.test(path.basename(relPosix))) return { protected: true, matched: raw };
      continue;
    }
    const ruleAbs = path.isAbsolute(normRule) ? path.resolve(normRule) : path.resolve(base, normRule);
    if (resolved === ruleAbs || isPathContainedWithin(resolved, ruleAbs)) {
      return { protected: true, matched: raw };
    }
  }
  return { protected: false };
}

function globPatternToRegExp(glob: string): RegExp {
  const esc = (c: string) => c.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  let out = '^';
  for (let i = 0; i < glob.length; i++) {
    const c = glob[i]!;
    if (c === '*') {
      if (glob[i + 1] === '*') { out += '.*'; i += 1; }
      else out += '[^/]*';
    } else out += esc(c);
  }
  return new RegExp(out + '$');
}
