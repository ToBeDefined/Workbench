import fs from 'node:fs';
import path from 'node:path';

export class PathGuardError extends Error {
  readonly code = 'INVALID_INPUT';
  readonly domainCode = 'INVALID_INPUT';
  readonly reasonCode: string;

  constructor(reasonCode: string, message: string) {
    super(message);
    this.name = 'PathGuardError';
    this.reasonCode = reasonCode;
  }
}

/** Resolves symlinks via fs.realpathSync.native; throws INVALID_INPUT if path does not exist (never string-join fallback). */
export function canonicalRealpath(p: string): string {
  if (typeof p !== 'string' || p.length === 0 || p.includes('\0')) {
    throw new PathGuardError('invalid_path', `Path must be a non-empty string without NUL: ${String(p)}`);
  }
  let real: string;
  try {
    real = fs.realpathSync.native(p);
  } catch (err) {
    throw new PathGuardError('path_not_exists', `Path does not exist or cannot be resolved with realpath: ${p} (${(err as Error).message})`);
  }
  const root = path.parse(real).root;
  while (real.length > root.length && (real.endsWith(path.sep) || real.endsWith('/'))) {
    real = real.slice(0, -1);
  }
  return real;
}

/**
 * Component-boundary descendant check: /Git/FutuClient1 and /Git/FutuClient10 are NOT ancestors of each other,
 * while /Git/FutuClient1/src IS a descendant of /Git/FutuClient1. Inputs should already be canonical real paths.
 */
export function isSameOrDescendant(childReal: string, parentReal: string): boolean {
  if (typeof childReal !== 'string' || typeof parentReal !== 'string' || !childReal || !parentReal) return false;
  let child = childReal;
  let parent = parentReal;
  const root = path.parse(parent).root;
  while (parent.length > root.length && parent.endsWith(path.sep)) parent = parent.slice(0, -1);
  const childRoot = path.parse(child).root;
  while (child.length > childRoot.length && child.endsWith(path.sep)) child = child.slice(0, -1);

  if (process.platform === 'win32') {
    child = child.toLowerCase();
    parent = parent.toLowerCase();
  }
  const rel = path.relative(parent, child);
  return rel === '' || (!rel.startsWith('..' + path.sep) && rel !== '..' && !path.isAbsolute(rel));
}

export function pathsOverlap(aReal: string, bReal: string): boolean {
  return isSameOrDescendant(aReal, bReal) || isSameOrDescendant(bReal, aReal);
}

/** Read-only walk from realPath upward returning ancestor marker file/dir paths (deepest first). */
export function findAncestorRootMarkers(realPath: string, markerName = '.futuclient-root'): string[] {
  const markers: string[] = [];
  let cur = path.resolve(realPath);
  const root = path.parse(cur).root;
  for (;;) {
    const markerPath = path.join(cur, markerName);
    if (fs.existsSync(markerPath)) markers.push(markerPath);
    if (cur === root) break;
    const parent = path.dirname(cur);
    if (parent === cur) break;
    cur = parent;
  }
  return markers;
}
