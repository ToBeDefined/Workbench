import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import {
  canonicalRealpath,
  isSameOrDescendant,
  pathsOverlap,
  findAncestorRootMarkers,
  PathGuardError,
} from '@wb/workspace/pool/path-guards';

const tmpRoots: string[] = [];
function makeTmp(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-path-guard-test-'));
  tmpRoots.push(d);
  return d;
}

afterEach(() => {
  while (tmpRoots.length) {
    try { fs.rmSync(tmpRoots.pop()!, { recursive: true, force: true }); } catch {}
  }
});

describe('path-guards canonicalRealpath and component-boundary overlap', () => {
  it('resolves symlinks to identical realpath on macOS and rejects non-existent paths with INVALID_INPUT (no string fallback)', () => {
    const root = makeTmp();
    const realDir = path.join(root, 'FutuClient1');
    fs.mkdirSync(realDir, { recursive: true });
    const aliasDir = path.join(root, 'alias-fc1');
    fs.symlinkSync(realDir, aliasDir);

    const a = canonicalRealpath(aliasDir);
    const b = canonicalRealpath(realDir);
    expect(a).toBe(b);
    expect(a).not.toContain('alias-fc1');

    // /tmp symlink resolution via realpath.native (macOS /tmp -> /private/tmp)
    expect(canonicalRealpath(os.tmpdir()).endsWith('T') || fs.realpathSync(os.tmpdir()) === canonicalRealpath(os.tmpdir())).toBe(true);

    expect(() => canonicalRealpath(path.join(root, 'does-not-exist'))).toThrowError(PathGuardError);
    try {
      canonicalRealpath(path.join(root, 'does-not-exist'));
    } catch (err) {
      expect((err as PathGuardError).code).toBe('INVALID_INPUT');
      expect((err as PathGuardError).reasonCode).toBe('path_not_exists');
    }
  });

  it('uses component-boundary ancestor checks: FutuClient1 vs FutuClient10 never overlap, /Git overlaps descendants', () => {
    expect(isSameOrDescendant('/Git/FutuClient10', '/Git/FutuClient1')).toBe(false);
    expect(isSameOrDescendant('/Git/FutuClient1', '/Git/FutuClient10')).toBe(false);
    expect(pathsOverlap('/Git/FutuClient1', '/Git/FutuClient10')).toBe(false);

    expect(isSameOrDescendant('/Git/FutuClient2', '/Git')).toBe(true);
    expect(isSameOrDescendant('/Git/FutuClient2/sub/src', '/Git/FutuClient2')).toBe(true);
    expect(isSameOrDescendant('/Git/FutuClient2', '/Git/FutuClient2')).toBe(true);
    expect(pathsOverlap('/Git', '/Git/FutuClient2')).toBe(true);
    expect(pathsOverlap('/Git/FutuClient2', '/Git')).toBe(true);
    expect(isSameOrDescendant('/Git', '/Git/FutuClient2')).toBe(false);
  });

  it('finds .futuclient-root ancestor markers read-only from deepest to root', () => {
    const root = makeTmp();
    const outer = path.join(root, 'FutuClient1');
    const inner = path.join(outer, 'ios', 'App');
    fs.mkdirSync(inner, { recursive: true });
    fs.writeFileSync(path.join(root, '.futuclient-root'), 'root-marker');
    fs.writeFileSync(path.join(outer, '.futuclient-root'), 'outer-marker');

    const markers = findAncestorRootMarkers(inner, '.futuclient-root');
    const markerDirs = markers.map((m) => path.dirname(m));
    expect(markerDirs).toContain(path.resolve(outer));
    expect(markerDirs.map((d) => fs.realpathSync(d))).toContain(fs.realpathSync(root));
    // Deepest first: outer comes before root
    expect(markerDirs.findIndex((d) => d.endsWith('FutuClient1'))).toBeLessThan(markerDirs.findIndex((d) => path.basename(d) === path.basename(root)));
    // Inner dir never modified by read-only marker lookup
    expect(fs.existsSync(path.join(inner, '.futuclient-root'))).toBe(false);
  });
});
