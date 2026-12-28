import fs from 'node:fs';
import path from 'node:path';

export interface DiscoverOmpSessionsOptions {
  roots?: string | readonly string[];
  /** Optional PI_CODING_AGENT_DIR / profile dir (its sessions/ subdirectory scanned if present, else dir itself). */
  profileDir?: string;
  agentDir?: string;
  projectCwd?: string;
  maxFiles?: number;
  maxDepth?: number;
  cache?: Map<string, { size: number; mtimeMs: number; result: DiscoveredOmpSession }>;
}

export interface DiscoveredOmpSession {
  path: string;
  filePath: string;
  sessionId: string;
  title?: string;
  titleSlot?: Record<string, unknown>;
  cwd?: string;
  header?: Record<string, unknown>;
  version?: number;
  sizeBytes: number;
  mtimeMs: number;
  ino: number;
  cacheHit?: boolean;
}

export interface DiscoverOmpSessionsResult {
  sessions: DiscoveredOmpSession[];
  scannedFiles: number;
  cacheHits: number;
  skippedFiles: number;
}

const defaultCache = new Map<string, { size: number; mtimeMs: number; result: DiscoveredOmpSession }>();

function readFirstLines(filePath: string, maxBytes = 32 * 1024): Record<string, unknown>[] {
  const fd = fs.openSync(filePath, fs.constants.O_RDONLY | (fs.constants.O_NOFOLLOW ?? 0));
  try {
    const st = fs.fstatSync(fd);
    const len = Math.min(st.size, maxBytes);
    if (len <= 0) return [];
    const buf = Buffer.alloc(len);
    const n = fs.readSync(fd, buf, 0, len, 0);
    const text = buf.subarray(0, n).toString('utf8');
    const lines = text.split('\n');
    // Last element may be half line if not newline-terminated; drop last unless text ended with \n
    if (!text.endsWith('\n')) lines.pop();
    const out: Record<string, unknown>[] = [];
    for (const l of lines.slice(0, 64)) {
      const t = l.trim();
      if (!t) continue;
      try {
        const obj = JSON.parse(t);
        if (obj && typeof obj === 'object' && !Array.isArray(obj)) out.push(obj as Record<string, unknown>);
      } catch {
        // Ignore malformed early line without failing discovery
      }
    }
    return out;
  } finally {
    fs.closeSync(fd);
  }
}

export function parseOmpSessionHeadLines(lines: Record<string, unknown>[], fallbackSessionId: string): { sessionId: string; title?: string; titleSlot?: Record<string, unknown>; header?: Record<string, unknown>; version?: number; cwd?: string } {
  let header: Record<string, unknown> | undefined;
  let titleSlot: Record<string, unknown> | undefined;
  let title: string | undefined;

  for (const l of lines) {
    if (l.type === 'session' && !header) header = l;
    if (l.type === 'title') {
      titleSlot = l;
      if (typeof l.title === 'string' && l.title.trim()) title = l.title;
    }
    if (!title && l.type === 'summary' && typeof l.summary === 'string' && l.summary.trim()) {
      title = l.summary;
    }
  }
  if (!title && titleSlot && typeof titleSlot.title === 'string') title = titleSlot.title;

  const sessionId = header && typeof header.id === 'string' && header.id ? header.id : fallbackSessionId;
  const cwd = header && typeof header.cwd === 'string' ? header.cwd : undefined;
  const version = header && typeof header.version === 'number' ? header.version : undefined;

  return {
    sessionId,
    ...(title !== undefined ? { title } : {}),
    ...(titleSlot !== undefined ? { titleSlot } : {}),
    ...(header !== undefined ? { header } : {}),
    ...(version !== undefined ? { version } : {}),
    ...(cwd !== undefined ? { cwd } : {}),
  };
}

export function resolveOmpSessionsRoots(opts: DiscoverOmpSessionsOptions): string[] {
  const roots = new Set<string>();
  const raw = opts.roots;
  if (typeof raw === 'string') {
    if (raw) roots.add(path.resolve(raw));
  } else if (Array.isArray(raw)) {
    for (const r of raw) if (typeof r === 'string' && r) roots.add(path.resolve(r));
  }
  const dirsToInspect = [opts.profileDir, opts.agentDir].filter((d): d is string => typeof d === 'string' && d.length > 0);
  for (const d of dirsToInspect) {
    const sessSub = path.join(path.resolve(d), 'sessions');
    roots.add(fs.existsSync(sessSub) && fs.statSync(sessSub).isDirectory() ? sessSub : path.resolve(d));
  }
  return [...roots];
}

export function discoverOmpSessions(opts: DiscoverOmpSessionsOptions | readonly string[]): DiscoverOmpSessionsResult {
  const options: DiscoverOmpSessionsOptions = Array.isArray(opts) ? { roots: opts } : (opts as DiscoverOmpSessionsOptions);
  const roots = resolveOmpSessionsRoots(options);
  const maxFiles = options.maxFiles ?? 2_000;
  const maxDepth = options.maxDepth ?? 8;
  const cache = options.cache ?? defaultCache;

  let scannedFiles = 0;
  let cacheHits = 0;
  let skippedFiles = 0;
  const sessions: DiscoveredOmpSession[] = [];

  for (const root of roots) {
    if (!fs.existsSync(root)) continue;
    const stack: Array<{ dir: string; depth: number }> = [{ dir: root, depth: 0 }];
    while (stack.length > 0 && scannedFiles < maxFiles) {
      const { dir, depth } = stack.pop()!;
      let entries: fs.Dirent[];
      try { entries = fs.readdirSync(dir, { withFileTypes: true }); } catch { continue; }
      for (const ent of entries) {
        if (scannedFiles >= maxFiles) break;
        if (ent.isSymbolicLink()) { skippedFiles += 1; continue; }
        const full = path.join(dir, ent.name);
        if (ent.isDirectory()) {
          if (depth < maxDepth) stack.push({ dir: full, depth: depth + 1 });
          continue;
        }
        if (!ent.isFile() || !ent.name.endsWith('.jsonl')) continue;
        scannedFiles += 1;
        let st: fs.Stats;
        try { st = fs.statSync(full); } catch { continue; }

        const prev = cache.get(full);
        if (prev && prev.size === st.size && prev.mtimeMs === st.mtimeMs) {
          cacheHits += 1;
          sessions.push({ ...prev.result, cacheHit: true });
          continue;
        }

        const stem = path.basename(ent.name, '.jsonl');
        const underscorePart = stem.includes('_') ? stem.slice(stem.lastIndexOf('_') + 1) : stem;
        const lines = readFirstLines(full);
        const parsed = parseOmpSessionHeadLines(lines, underscorePart || stem);
        const rec: DiscoveredOmpSession = {
          path: full,
          filePath: full,
          sessionId: parsed.sessionId,
          ...(parsed.title !== undefined ? { title: parsed.title } : {}),
          ...(parsed.titleSlot !== undefined ? { titleSlot: parsed.titleSlot } : {}),
          ...(parsed.cwd !== undefined ? { cwd: parsed.cwd } : {}),
          ...(parsed.header !== undefined ? { header: parsed.header } : {}),
          ...(parsed.version !== undefined ? { version: parsed.version } : {}),
          sizeBytes: st.size,
          mtimeMs: st.mtimeMs,
          ino: st.ino,
        };
        cache.set(full, { size: st.size, mtimeMs: st.mtimeMs, result: rec });
        sessions.push({ ...rec });
      }
    }
  }

  sessions.sort((a, b) => a.path.localeCompare(b.path));
  void options.projectCwd;
  return { sessions, scannedFiles, cacheHits, skippedFiles };
}

export function clearOmpDiscoveryCache(): void {
  defaultCache.clear();
}
