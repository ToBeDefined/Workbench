import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';

export interface ProtectedManifest {
  version: 1;
  files: Record<string, string>;
  contentsBase64: Record<string, string>;
  watchedDirs: string[];
  missingRules: string[];
  createdAt: number;
}

export interface ProtectedCheckResult {
  ok: boolean;
  changed: string[];
  added: string[];
  removed: string[];
}

const MAX_FILE_BYTES_FOR_BASE64 = 2 * 1024 * 1024;
const MAX_DIR_FILES = 1_000;
const SKIP_DIR_NAMES = new Set(['.git', 'node_modules', 'DerivedData', '.build']);

function sha256Hex(buf: Buffer): string {
  return crypto.createHash('sha256').update(buf).digest('hex');
}

function isInside(child: string, parent: string): boolean {
  const rel = path.relative(parent, child);
  return rel === '' || (!rel.startsWith('..') && !path.isAbsolute(rel));
}

function toRelPosix(p: string): string {
  return p.split(path.sep).join('/');
}

function assertSafeRelRule(rule: string): void {
  if (!rule || path.isAbsolute(rule) || rule.includes('\0') || rule.includes('*')) {
    throw new Error(`Unsupported protectedPaths entry for file hash baseline (must be literal relative path, got '${rule}')`);
  }
  const norm = path.normalize(rule);
  if (norm.startsWith('..') || path.isAbsolute(norm)) {
    throw new Error(`Protected path escapes worktree root: '${rule}'`);
  }
}

function walkFiles(absDir: string, rootDir: string, out: string[]): void {
  if (!fs.existsSync(absDir)) return;
  let entries: fs.Dirent[];
  try { entries = fs.readdirSync(absDir, { withFileTypes: true }); } catch { return; }
  entries.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
  for (const e of entries) {
    if (e.isDirectory() && SKIP_DIR_NAMES.has(e.name)) continue;
    const full = path.join(absDir, e.name);
    const rel = toRelPosix(path.relative(rootDir, full));
    if (e.isSymbolicLink()) {
      try {
        const real = fs.realpathSync(full);
        if (!isInside(real, rootDir)) continue;
        if (fs.statSync(real).isFile()) out.push(rel);
        else if (fs.statSync(real).isDirectory()) walkFiles(full, rootDir, out);
      } catch {}
    } else if (e.isFile()) {
      out.push(rel);
    } else if (e.isDirectory()) {
      if (out.length >= MAX_DIR_FILES) return;
      walkFiles(full, rootDir, out);
    }
    if (out.length >= MAX_DIR_FILES) return;
  }
}

export function buildProtectedManifest(worktreePath: string, protectedRules: readonly string[]): ProtectedManifest {
  const root = path.resolve(worktreePath);
  const files: Record<string, string> = {};
  const contentsBase64: Record<string, string> = {};
  const watchedDirs: string[] = [];
  const missingRules: string[] = [];

  for (const raw of protectedRules) {
    assertSafeRelRule(raw);
    const relClean = path.normalize(raw).replace(/\/+$/, '');
    const abs = path.resolve(root, relClean);
    if (!isInside(abs, root)) throw new Error(`Protected path escapes root: '${raw}'`);

    let stat: fs.Stats | undefined;
    try { stat = fs.statSync(abs); } catch { stat = undefined; }
    if (!stat) {
      missingRules.push(toRelPosix(relClean));
      watchedDirs.push(toRelPosix(relClean));
      continue;
    }
    if (stat.isDirectory()) {
      const dirRel = toRelPosix(relClean);
      watchedDirs.push(dirRel);
      const list: string[] = [];
      walkFiles(abs, root, list);
      for (const rel of list) {
        const buf = fs.readFileSync(path.resolve(root, rel));
        files[rel] = sha256Hex(buf);
        if (buf.length <= MAX_FILE_BYTES_FOR_BASE64) contentsBase64[rel] = buf.toString('base64');
      }
    } else {
      const buf = fs.readFileSync(abs);
      const relKey = toRelPosix(relClean);
      files[relKey] = sha256Hex(buf);
      if (buf.length <= MAX_FILE_BYTES_FOR_BASE64) contentsBase64[relKey] = buf.toString('base64');
    }
  }

  return { version: 1, files, contentsBase64, watchedDirs: [...new Set(watchedDirs)].sort(), missingRules: missingRules.sort(), createdAt: Date.now() };
}

export function checkProtectedManifest(worktreePath: string, manifest: ProtectedManifest): ProtectedCheckResult {
  const root = path.resolve(worktreePath);
  const currentKeys = new Set<string>();
  for (const d of manifest.watchedDirs) {
    const list: string[] = [];
    walkFiles(path.resolve(root, d), root, list);
    for (const f of list) currentKeys.add(f);
  }
  for (const f of Object.keys(manifest.files)) {
    if (fs.existsSync(path.resolve(root, f))) currentKeys.add(f);
  }

  const baselineKeys = new Set(Object.keys(manifest.files));
  const changed: string[] = [];
  const removed: string[] = [];
  for (const key of [...baselineKeys].sort()) {
    if (!currentKeys.has(key)) {
      removed.push(key);
      continue;
    }
    const abs = path.resolve(root, key);
    try {
      const sha = sha256Hex(fs.readFileSync(abs));
      if (sha !== manifest.files[key]) changed.push(key);
    } catch {
      changed.push(key);
    }
  }
  const added = [...currentKeys].filter((k) => !baselineKeys.has(k)).sort();
  return {
    ok: changed.length === 0 && added.length === 0 && removed.length === 0,
    changed,
    added,
    removed,
  };
}

export function restoreProtectedManifest(worktreePath: string, manifest: ProtectedManifest, check: ProtectedCheckResult): void {
  const root = path.resolve(worktreePath);
  // Only ever unlink files inside watched dirs or explicitly baselined files that are reported `added` (never recursive rm -rf).
  for (const rel of check.added) {
    const abs = path.resolve(root, rel);
    if (!isInside(abs, root)) continue;
    try {
      if (fs.existsSync(abs) && fs.statSync(abs).isFile()) fs.unlinkSync(abs);
    } catch {}
  }
  for (const [rel, b64] of Object.entries(manifest.contentsBase64)) {
    const abs = path.resolve(root, rel);
    if (!isInside(abs, root)) continue;
    try {
      fs.mkdirSync(path.dirname(abs), { recursive: true, mode: 0o700 });
      fs.writeFileSync(abs, Buffer.from(b64, 'base64'));
    } catch {}
  }
}

function manifestFilePath(stateDir: string, taskId: string): string {
  const safeTask = taskId.replace(/[^A-Za-z0-9_-]/g, '_').slice(0, 96);
  return path.join(stateDir, 'protected-manifests', `${safeTask}.json`);
}

export function saveProtectedManifest(stateDir: string, taskId: string, manifest: ProtectedManifest): void {
  const file = manifestFilePath(stateDir, taskId);
  fs.mkdirSync(path.dirname(file), { recursive: true, mode: 0o700 });
  try { fs.chmodSync(path.dirname(file), 0o700); } catch {}
  const tmp = `${file}.tmp_${process.pid}_${Date.now()}`;
  fs.writeFileSync(tmp, JSON.stringify(manifest), { mode: 0o600 });
  fs.renameSync(tmp, file);
  try { fs.chmodSync(file, 0o600); } catch {}
}

export function loadProtectedManifest(stateDir: string, taskId: string): ProtectedManifest | null {
  const file = manifestFilePath(stateDir, taskId);
  try {
    if (!fs.existsSync(file)) return null;
    const parsed = JSON.parse(fs.readFileSync(file, 'utf8')) as ProtectedManifest;
    if (parsed && parsed.version === 1 && parsed.files && Array.isArray(parsed.watchedDirs)) return parsed;
    return null;
  } catch {
    return null;
  }
}
