import fs from 'node:fs';
import path from 'node:path';
import {
  RepoEntrySchema,
  WorkspaceTopologySchema,
  type RepoEntry,
  type WorkspaceTopology,
} from '@wb/contracts/workspace';

export interface ScanOptions {
  maxDepth?: number;
  exclude?: string[];
  maxDirs?: number;
}

/** Directories never descended into (and never reported as repos), always skipped to protect .git internals. */
export const ALWAYS_SKIP_DIR_NAMES = new Set(['.git', '.repo']);

export const DEFAULT_SCAN_EXCLUDE_DIR_NAMES = [
  'node_modules',
  'Pods',
  'build',
  'DerivedData',
  'vendor',
  'dist',
  'target',
  '.gradle',
  '.next',
  'coverage',
];

function isSymlink(p: string): boolean {
  try { return fs.lstatSync(p).isSymbolicLink(); } catch { return false; }
}

function isDirNoSymlink(p: string): boolean {
  try {
    const st = fs.lstatSync(p);
    return st.isDirectory() && !st.isSymbolicLink();
  } catch { return false; }
}

function fileOrDirExistsNoSymlink(p: string): boolean {
  try {
    const st = fs.lstatSync(p);
    return !st.isSymbolicLink() && (st.isDirectory() || st.isFile());
  } catch { return false; }
}

function hasGitMarker(dir: string): boolean {
  return fileOrDirExistsNoSymlink(path.join(dir, '.git'));
}

function buildSkipSet(opts?: ScanOptions): Set<string> {
  const skip = new Set<string>(ALWAYS_SKIP_DIR_NAMES);
  for (const d of DEFAULT_SCAN_EXCLUDE_DIR_NAMES) skip.add(d);
  for (const e of opts?.exclude ?? []) skip.add(e);
  return skip;
}

function detectBranchName(repoDir: string): string {
  try {
    const dotGit = path.join(repoDir, '.git');
    const st = fs.lstatSync(dotGit);
    if (st.isSymbolicLink()) return 'main';
    let headPath = path.join(dotGit, 'HEAD');
    if (st.isFile()) {
      const text = fs.readFileSync(dotGit, 'utf8');
      const m = /^gitdir:\s*(.+)\s*$/m.exec(text);
      if (!m) return 'main';
      headPath = path.join(path.resolve(repoDir, m[1]!.trim()), 'HEAD');
    }
    const head = fs.readFileSync(headPath, 'utf8').trim();
    const refMatch = /^ref:\s*refs\/heads\/(.+)$/.exec(head);
    return refMatch ? refMatch[1]!.trim() : 'main';
  } catch {
    return 'main';
  }
}

interface RepoCandidate {
  absDir: string;
  relPath: string;
  defaultBranch: string;
}

function collectRepoCandidates(rootDir: string, opts: ScanOptions = {}): RepoCandidate[] {
  const absRoot = path.resolve(rootDir);
  if (!fs.existsSync(absRoot) || !fs.statSync(absRoot).isDirectory()) {
    throw new Error(`rootDir does not exist or is not a directory: ${rootDir}`);
  }
  const maxDepth = opts.maxDepth ?? 4;
  const maxDirs = opts.maxDirs ?? 20_000;
  const skip = buildSkipSet(opts);
  const out: RepoCandidate[] = [];
  let visitedDirs = 0;

  const rootIsRepo = hasGitMarker(absRoot);
  if (rootIsRepo) {
    const baseName = path.basename(absRoot) || 'root';
    out.push({ absDir: absRoot, relPath: baseName, defaultBranch: detectBranchName(absRoot) });
  }

  // DFS bounded by depth and visited directory budget; never follows symlinks.
  const stack: Array<{ dir: string; depth: number }> = [{ dir: absRoot, depth: 0 }];
  while (stack.length > 0 && visitedDirs < maxDirs) {
    const item = stack.pop()!;
    if (item.depth >= maxDepth) continue;
    let entries: fs.Dirent[];
    try {
      entries = fs.readdirSync(item.dir, { withFileTypes: true });
    } catch {
      continue;
    }
    // Deterministic traversal order (sorted names ascending)
    entries.sort((a, b) => a.name.localeCompare(b.name));
    const childrenToVisit: Array<{ dir: string; depth: number }> = [];
    for (const entry of entries) {
      if (!entry.isDirectory()) continue; // Dirent from readdir doesn't follow symlink; isDirectory() false for symlink-to-dir
      const name = entry.name;
      if (ALWAYS_SKIP_DIR_NAMES.has(name) || skip.has(name)) continue;
      if (name === '.git') continue;
      const full = path.join(item.dir, name);
      if (isSymlink(full) || !isDirNoSymlink(full)) continue;
      visitedDirs += 1;
      if (visitedDirs > maxDirs) break;

      if (hasGitMarker(full)) {
        const rel = path.relative(absRoot, full).split(path.sep).join('/');
        out.push({ absDir: full, relPath: rel, defaultBranch: detectBranchName(full) });
      }
      childrenToVisit.push({ dir: full, depth: item.depth + 1 });
    }
    // Push reverse so smaller names are popped/visited first (deterministic output)
    for (let i = childrenToVisit.length - 1; i >= 0; i--) stack.push(childrenToVisit[i]!);
  }

  out.sort((a, b) => a.relPath.localeCompare(b.relPath));
  return out;
}

export async function scanGitRepos(rootDir: string, opts: ScanOptions = {}): Promise<RepoEntry[]> {
  const absRoot = path.resolve(rootDir);
  const candidates = collectRepoCandidates(absRoot, opts);
  const repos: RepoEntry[] = [];
  const seenIds = new Set<string>();

  for (const c of candidates) {
    // Never emit entries outside rootDir (defense against path escape)
    const relCheck = path.relative(absRoot, c.absDir);
    if (relCheck.startsWith('..' + path.sep) || relCheck === '..' || path.isAbsolute(relCheck)) continue;
    let id = c.relPath;
    let suffix = 2;
    while (seenIds.has(id)) id = `${c.relPath}-${suffix++}`;
    seenIds.add(id);
    repos.push(RepoEntrySchema.parse({
      id,
      relPath: c.relPath,
      originalRoot: c.absDir,
      defaultBranch: c.defaultBranch || 'main',
    }));
  }
  return repos;
}

export async function discoverWorkspaceTopology(rootDir: string, opts: ScanOptions = {}): Promise<WorkspaceTopology> {
  const absRoot = path.resolve(rootDir);
  if (fileOrDirExistsNoSymlink(path.join(absRoot, '.gitmodules'))) {
    return WorkspaceTopologySchema.parse('submodules');
  }
  if (fileOrDirExistsNoSymlink(path.join(absRoot, '.repo', 'manifest.xml')) || isDirNoSymlink(path.join(absRoot, '.repo', 'manifests'))) {
    return WorkspaceTopologySchema.parse('repo-manifest');
  }

  const rootIsRepo = hasGitMarker(absRoot);
  const repos = await scanGitRepos(absRoot, opts);
  if (rootIsRepo) {
    // Root repo entry is included in repos[0] when present; nested independent repos are repos.length - 1
    const nestedCount = repos.filter((r) => path.resolve(r.originalRoot) !== absRoot).length;
    return WorkspaceTopologySchema.parse(nestedCount >= 1 ? 'multi-git' : 'single-git');
  }

  // Non-repo root: >=2 child git repos under root -> multi-git; otherwise plain
  const childRepos = repos.filter((r) => path.resolve(r.originalRoot) !== absRoot);
  if (childRepos.length >= 2) return WorkspaceTopologySchema.parse('multi-git');
  return WorkspaceTopologySchema.parse('plain');
}

function decodeXmlEntities(input: string): string {
  return input.replace(/&(amp|lt|gt|quot|apos|#\d+|#x[0-9a-fA-F]+);/g, (whole, entity: string) => {
    switch (entity) {
      case 'amp': return '&';
      case 'lt': return '<';
      case 'gt': return '>';
      case 'quot': return '"';
      case 'apos': return "'";
      default:
        if (entity.startsWith('#x')) return String.fromCodePoint(parseInt(entity.slice(2), 16));
        if (entity.startsWith('#')) return String.fromCodePoint(parseInt(entity.slice(1), 10));
        return whole;
    }
  });
}

function parseTagAttributes(attrText: string): Record<string, string> {
  const attrs: Record<string, string> = {};
  const re = /([\w:-]+)\s*=\s*(?:"([^"]*)"|'([^']*)')/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(attrText)) !== null) {
    attrs[m[1]!] = decodeXmlEntities(m[2] !== undefined ? m[2] : m[3]!);
  }
  return attrs;
}

function findRepoRootForManifest(manifestXmlPath: string): string {
  let cur = path.dirname(path.resolve(manifestXmlPath));
  for (let i = 0; i < 8; i++) {
    if (path.basename(cur) === '.repo') return path.dirname(cur);
    const parent = path.dirname(cur);
    if (parent === cur) break;
    cur = parent;
  }
  return path.dirname(path.resolve(manifestXmlPath));
}

function safeManifestRepoId(rawName: string, relPath: string): { id: string; gitlabProjectPath?: string } {
  let name = rawName.trim();
  // Never persist embedded credentials or full private remote URLs: strip scheme/userinfo to project path key only
  if (/^[a-zA-Z][a-zA-Z0-9+.-]*:\/\//.test(name) || name.startsWith('git@')) {
    name = name.replace(/^[a-zA-Z][a-zA-Z0-9+.-]*:\/\//, '').replace(/^git@[^:/]+:/, '');
    name = name.replace(/^[^/]+\//, '');
  }
  name = name.replace(/^\/+/, '').replace(/\.git$/, '');
  if (!name || /[\s\\]/.test(name)) name = relPath.replace(/\//g, '-');
  return { id: name, gitlabProjectPath: name };
}

/** Read-only extraction of <project name=... path=... revision?...> from Android repo tool manifest XML. */
export function readRepoManifestProjects(manifestXmlPath: string): RepoEntry[] {
  const xml = fs.readFileSync(manifestXmlPath, 'utf8');
  const rootDir = findRepoRootForManifest(manifestXmlPath);
  const tagRe = /<project\b([^>]*?)(?:\/>|>)/g;
  const out: RepoEntry[] = [];
  const seenIds = new Set<string>();
  let m: RegExpExecArray | null;

  while ((m = tagRe.exec(xml)) !== null) {
    const attrs = parseTagAttributes(m[1] || '');
    const rawName = attrs.name || '';
    if (!rawName) continue;
    const rawPath = attrs.path !== undefined && attrs.path !== '' ? attrs.path : rawName;
    const relPosix = rawPath.replace(/\\/g, '/').replace(/^\.\//, '').replace(/\/+$/, '');

    let repo: RepoEntry;
    try {
      const safe = safeManifestRepoId(rawName, relPosix);
      let id = safe.id;
      let n = 2;
      while (seenIds.has(id)) id = `${safe.id}-${n++}`;
      seenIds.add(id);
      repo = RepoEntrySchema.parse({
        id,
        relPath: relPosix,
        originalRoot: path.resolve(rootDir, relPosix),
        defaultBranch: attrs.revision ? attrs.revision : 'main',
        ...(safe.gitlabProjectPath ? { gitlabProjectPath: safe.gitlabProjectPath } : {}),
      });
    } catch (err) {
      const e = new Error(`Invalid <project> entry in manifest (unsafe or invalid relPath "${rawPath}"): ${(err as Error).message}`);
      (e as Error & { code?: string }).code = 'INVALID_INPUT';
      throw e;
    }
    out.push(repo);
  }
  return out;
}
