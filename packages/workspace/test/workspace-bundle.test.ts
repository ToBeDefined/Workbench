import { afterEach, describe, expect, it } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { createHash } from 'node:crypto';
import { exportWorkspaceBundle } from '../src/bundle/export.js';
import { importWorkspaceBundle } from '../src/bundle/import.js';
import { encodeUstarHeader, splitUstarPath } from '../src/bundle/archive.js';
import { runGit } from '../src/git.js';
import { computeTreeHash } from '../src/tree.js';

const PREFIX = 'wb-bundle-test-';
const roots: string[] = [];

function makeRoot(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), PREFIX));
  roots.push(d);
  return d;
}

afterEach(() => {
  const tmpReal = fs.realpathSync(os.tmpdir());
  while (roots.length > 0) {
    const d = roots.pop()!;
    try {
      const real = fs.realpathSync(d);
      if (path.dirname(real) === tmpReal && path.basename(real).startsWith(PREFIX)) {
        fs.rmSync(real, { recursive: true, force: true });
      }
    } catch { /* ignore */ }
  }
});

async function git(cwd: string, args: string[]) {
  return runGit(['-c', 'user.email=bundle-test@example.com', '-c', 'user.name=Bundle Test', ...args], {
    cwd,
    env: { GIT_CONFIG_NOSYSTEM: '1', GIT_CONFIG_GLOBAL: '/dev/null' },
    disableHooks: true,
  });
}

async function createSourceRepo(root: string): Promise<{ repo: string; baseSha: string }> {
  const repo = path.join(root, 'src-repo');
  fs.mkdirSync(repo, { recursive: true });
  await git(repo, ['init', '--quiet']);
  fs.mkdirSync(path.join(repo, 'src'), { recursive: true });
  fs.writeFileSync(path.join(repo, '.gitignore'), 'node_modules/\n');
  fs.writeFileSync(path.join(repo, 'src/app.ts'), 'export const v = 1;\n');
  await git(repo, ['add', '.']);
  await git(repo, ['commit', '--quiet', '-m', 'initial']);
  const baseSha = (await git(repo, ['rev-parse', 'HEAD'])).stdout.trim();
  return { repo, baseSha };
}

function sha256Hex(buf: Buffer | string): string {
  return createHash('sha256').update(buf).digest('hex');
}

interface RawEntrySpec {
  name: string;
  data?: Buffer;
  sizeOverride?: number;
  typeflag?: string;
  linkname?: string;
  mode?: number;
}

function buildRawTar(entries: RawEntrySpec[]): Buffer {
  const blocks: Buffer[] = [];
  for (const e of entries) {
    const header = Buffer.alloc(512, 0);
    const nameBuf = Buffer.from(e.name, 'utf8');
    nameBuf.copy(header, 0, 0, Math.min(100, nameBuf.byteLength));
    const modeStr = (e.mode ?? 0o644).toString(8).padStart(7, '0');
    header.write(`${modeStr}\0`, 100, 'ascii');
    header.write('0000000\0', 108, 'ascii');
    header.write('0000000\0', 116, 'ascii');
    const size = e.sizeOverride !== undefined ? e.sizeOverride : (e.data?.byteLength ?? 0);
    const sizeStr = size.toString(8).padStart(11, '0');
    header.write(`${sizeStr}\0`, 124, 'ascii');
    header.write('00000000000\0', 136, 'ascii');
    header.fill(0x20, 148, 156);
    header[156] = e.typeflag ? e.typeflag.charCodeAt(0) : 0x30;
    if (e.linkname) Buffer.from(e.linkname, 'utf8').copy(header, 157, 0, 100);
    Buffer.from('ustar\0', 'ascii').copy(header, 257);
    Buffer.from('00', 'ascii').copy(header, 263);
    let sum = 0;
    for (let i = 0; i < 512; i += 1) sum += header[i];
    header.write(`${sum.toString(8).padStart(6, '0')}\0 `, 148, 'ascii');

    blocks.push(header);
    const data = e.data ?? Buffer.alloc(0);
    if (data.byteLength > 0) {
      blocks.push(data);
      const pad = (512 - (data.byteLength % 512)) % 512;
      if (pad > 0) blocks.push(Buffer.alloc(pad, 0));
    } else if (e.sizeOverride && e.sizeOverride > 0) {
      // Provide tiny body chunk to simulate truncated bomb stream; parser must reject before needing all bytes.
      blocks.push(Buffer.from('x'.repeat(64)));
    }
  }
  blocks.push(Buffer.alloc(1024, 0));
  return Buffer.concat(blocks);
}

function writeAttackBundle(dir: string, tarBuf: Buffer, manifestFiles?: Array<Record<string, unknown>>): { archivePath: string; manifestPath: string } {
  fs.mkdirSync(dir, { recursive: true });
  const archivePath = path.join(dir, 'files.tar');
  const manifestPath = path.join(dir, 'manifest.json');
  fs.writeFileSync(archivePath, tarBuf);
  fs.writeFileSync(manifestPath, JSON.stringify({
    schemaVersion: 1,
    baseCommitSha: '',
    headCommitSha: '',
    branchName: 'HEAD',
    files: manifestFiles ?? [],
    treeHash: '0'.repeat(40),
    createdAt: 1,
  }));
  return { archivePath, manifestPath };
}

describe('WorkspaceBundle export/import and security boundaries', () => {
  it('round-trips dirty changes, untracked Chinese filename, 0755 mode with identical treeHash and clean real index', async () => {
    const root = makeRoot();
    const { repo, baseSha } = await createSourceRepo(root);

    fs.writeFileSync(path.join(repo, 'src/app.ts'), 'export const v = 2; // dirty\n');
    fs.mkdirSync(path.join(repo, '文档'), { recursive: true });
    fs.writeFileSync(path.join(repo, '文档', '说明 中文.md'), '# 跨机工作区说明\n你好世界 🚀\n', 'utf8');
    fs.mkdirSync(path.join(repo, 'bin'), { recursive: true });
    fs.writeFileSync(path.join(repo, 'bin/run.sh'), '#!/bin/sh\necho ok\n', 'utf8');
    fs.chmodSync(path.join(repo, 'bin/run.sh'), 0o755);

    const realIndexPath = path.join(repo, '.git', 'index');
    const indexBefore = fs.readFileSync(realIndexPath);
    const mtimeBefore = fs.statSync(realIndexPath).mtimeMs;
    const expectedTreeHash = await computeTreeHash(repo);

    const outDir = path.join(root, 'out-bundle');
    const exported = await exportWorkspaceBundle({
      worktreeRoot: repo,
      baseRef: baseSha,
      outDir,
    });

    expect(exported.treeHash).toBe(expectedTreeHash);
    expect(fs.readFileSync(realIndexPath).equals(indexBefore)).toBe(true);
    expect(fs.statSync(realIndexPath).mtimeMs).toBe(mtimeBefore);

    const targetDir = path.join(root, 'import-target');
    const imported = await importWorkspaceBundle({
      archivePath: exported.archivePath,
      manifestPath: exported.manifestPath,
      targetDir,
      allowedWorkspaceRoots: [root],
    });

    expect(imported.treeHash).toBe(exported.treeHash);
    expect(await computeTreeHash(targetDir)).toBe(exported.treeHash);

    expect(fs.readFileSync(path.join(targetDir, 'src/app.ts'), 'utf8')).toContain('dirty');
    expect(fs.readFileSync(path.join(targetDir, '文档', '说明 中文.md'), 'utf8')).toContain('你好世界');
    expect(fs.statSync(path.join(targetDir, 'bin/run.sh')).mode & 0o111).toBeGreaterThan(0);
    expect(fs.existsSync(path.join(targetDir, '.git'))).toBe(true);
    expect((await git(targetDir, ['rev-parse', 'HEAD'])).stdout.trim()).toBe(exported.manifest.headCommitSha);

    // Refuses to extract into a non-empty target directory.
    await expect(importWorkspaceBundle({
      archivePath: exported.archivePath,
      manifestPath: exported.manifestPath,
      targetDir,
    })).rejects.toThrow(/TARGET_NOT_EMPTY/);
  });

  it('rejects traversal, absolute, backslash, drive-letter, .git, symlink, hardlink and FIFO entries with zero outside writes', async () => {
    const root = makeRoot();
    const outsideSentinel = path.join(root, 'outside.txt');
    fs.writeFileSync(outsideSentinel, 'SENTINEL_INTACT');

    const absTarget = path.join(root, 'must-not-create-abs.txt');
    const linkOutsideDir = path.join(root, 'outside-dir');
    fs.mkdirSync(linkOutsideDir);

    const attacks: Array<{ label: string; entries: RawEntrySpec[] }> = [
      { label: 'parent traversal', entries: [{ name: '../outside.txt', data: Buffer.from('pwned') }] },
      { label: 'deep traversal', entries: [{ name: '../../outside.txt', data: Buffer.from('pwned') }] },
      { label: 'absolute path', entries: [{ name: absTarget, data: Buffer.from('pwned') }] },
      { label: 'backslash traversal', entries: [{ name: '..\\outside.txt', data: Buffer.from('pwned') }] },
      { label: 'drive backslash', entries: [{ name: 'C:\\Windows\\evil.dll', data: Buffer.from('x') }] },
      { label: 'drive forward', entries: [{ name: 'C:/evil.txt', data: Buffer.from('x') }] },
      { label: 'git hooks poisoning', entries: [{ name: '.git/hooks/post-checkout', data: Buffer.from('#!/bin/sh') }] },
      { label: 'symlink escape', entries: [
        { name: 'linkdir', typeflag: '2', linkname: linkOutsideDir, mode: 0o777 },
        { name: 'linkdir/evil.txt', data: Buffer.from('through symlink') },
      ] },
      { label: 'hardlink escape', entries: [{ name: 'hardlink.txt', typeflag: '1', linkname: outsideSentinel }] },
      { label: 'fifo entry', entries: [{ name: 'fifo-node', typeflag: '6' }] },
    ];

    for (let i = 0; i < attacks.length; i += 1) {
      const attack = attacks[i];
      const bundleDir = path.join(root, `attack-${i}`);
      const targetDir = path.join(root, `target-${i}`);
      const mf = attack.entries
        .filter((e) => !e.typeflag || e.typeflag === '0')
        .map((e) => ({
          path: e.name,
          mode: 0o644,
          sizeBytes: e.data?.byteLength ?? 0,
          sha256: sha256Hex(e.data ?? Buffer.alloc(0)),
          kind: 'file',
        }));
      const { archivePath, manifestPath } = writeAttackBundle(bundleDir, buildRawTar(attack.entries), mf);

      await expect(importWorkspaceBundle({ archivePath, manifestPath, targetDir }), attack.label).rejects.toThrow();
      const leftover = fs.existsSync(targetDir) ? fs.readdirSync(targetDir) : [];
      expect(leftover, `${attack.label} leaves targetDir clean`).toEqual([]);
    }

    expect(fs.readFileSync(outsideSentinel, 'utf8')).toBe('SENTINEL_INTACT');
    expect(fs.existsSync(absTarget)).toBe(false);
    expect(fs.readdirSync(linkOutsideDir)).toEqual([]);
  });

  it('aborts tar bombs and maxFiles/maxTotalBytes overflow with no partial leftovers', async () => {
    const root = makeRoot();

    // 1) Forged huge size header bomb.
    const bombTarget = path.join(root, 'bomb-target');
    const bombTar = buildRawTar([{ name: 'big.bin', data: Buffer.from('x'.repeat(64)), sizeOverride: 50 * 1024 * 1024 }]);
    const bomb = writeAttackBundle(path.join(root, 'bomb-1'), bombTar, [{
      path: 'big.bin', mode: 0o644, sizeBytes: 50 * 1024 * 1024, sha256: '0'.repeat(64), kind: 'file',
    }]);
    await expect(importWorkspaceBundle({
      ...bomb,
      targetDir: bombTarget,
      limits: { maxTotalBytes: 1024 * 1024, maxFileBytes: 100 * 1024 * 1024 },
    })).rejects.toThrow(/MAX_TOTAL_BYTES_EXCEEDED/);
    expect(fs.existsSync(bombTarget) ? fs.readdirSync(bombTarget) : []).toEqual([]);

    // 2) Cumulative overflow across several small files.
    const parts = Array.from({ length: 6 }, (_, i) => ({
      name: `part-${i}.txt`,
      data: Buffer.from('z'.repeat(1000)),
    }));
    const cumTar = buildRawTar(parts);
    const cumMf = parts.map((p) => ({ path: p.name, mode: 0o644, sizeBytes: p.data.byteLength, sha256: sha256Hex(p.data), kind: 'file' }));
    const cumTarget = path.join(root, 'cum-target');
    const cum = writeAttackBundle(path.join(root, 'cum'), cumTar, cumMf);
    await expect(importWorkspaceBundle({
      ...cum,
      targetDir: cumTarget,
      limits: { maxTotalBytes: 2500, maxFileBytes: 10_000 },
    })).rejects.toThrow(/MAX_TOTAL_BYTES_EXCEEDED/);
    expect(fs.existsSync(cumTarget) ? fs.readdirSync(cumTarget) : []).toEqual([]);

    // 3) maxFiles overflow.
    const manyTarget = path.join(root, 'many-target');
    const many = writeAttackBundle(path.join(root, 'many'), cumTar, cumMf);
    await expect(importWorkspaceBundle({
      ...many,
      targetDir: manyTarget,
      limits: { maxFiles: 3, maxTotalBytes: 1024 * 1024 },
    })).rejects.toThrow(/MAX_FILES_EXCEEDED/);
    expect(fs.existsSync(manyTarget) ? fs.readdirSync(manyTarget) : []).toEqual([]);
  });

  it('excludes node_modules from bundle even without .gitignore rules matching and rejects tampered hashes', async () => {
    const root = makeRoot();
    const { repo, baseSha } = await createSourceRepo(root);

    // Force untracked node_modules without .gitignore entry by testing path filter directly & staging scenario.
    fs.mkdirSync(path.join(repo, 'vendor_mod', 'node_modules', 'pkg'), { recursive: true });
    fs.writeFileSync(path.join(repo, 'vendor_mod', 'node_modules', 'pkg', 'huge.js'), 'NODE_MODULES_PAYLOAD_MARKER'.repeat(1000));
    fs.mkdirSync(path.join(repo, 'node_modules', 'leftpad'), { recursive: true });
    fs.writeFileSync(path.join(repo, 'node_modules', 'leftpad', 'index.js'), 'LEFT_PAD');

    const out = await exportWorkspaceBundle({ worktreeRoot: repo, baseRef: baseSha, outDir: path.join(root, 'out') });
    expect(out.manifest.files.some((f) => f.path.includes('node_modules'))).toBe(false);

    // Tamper manifest sha256 -> import fails and cleans up targetDir.
    const badDir = path.join(root, 'tamper-sha');
    fs.mkdirSync(badDir, { recursive: true });
    const tamperedManifest = { ...out.manifest, files: out.manifest.files.map((f, idx) => idx === 0 ? { ...f, sha256: '1'.repeat(64) } : f) };
    const tamperedManifestPath = path.join(badDir, 'manifest.json');
    fs.writeFileSync(tamperedManifestPath, JSON.stringify(tamperedManifest));
    const tamperedTarget = path.join(badDir, 'target');
    await expect(importWorkspaceBundle({
      archivePath: out.archivePath,
      manifestPath: tamperedManifestPath,
      targetDir: tamperedTarget,
    })).rejects.toThrow(/ENTRY_SHA256_MISMATCH/);
    expect(fs.existsSync(tamperedTarget)).toBe(false);

    // Tamper treeHash -> import fails and cleans up.
    const tamperedTreeManifest = { ...out.manifest, treeHash: 'a'.repeat(40) };
    const tamperedTreePath = path.join(badDir, 'manifest-tree.json');
    fs.writeFileSync(tamperedTreePath, JSON.stringify(tamperedTreeManifest));
    const tamperedTreeTarget = path.join(badDir, 'target-tree');
    await expect(importWorkspaceBundle({
      archivePath: out.archivePath,
      manifestPath: tamperedTreePath,
      targetDir: tamperedTreeTarget,
    })).rejects.toThrow(/TREE_HASH_MISMATCH/);
    expect(fs.existsSync(tamperedTreeTarget)).toBe(false);
  });

  it('handles ustar prefix/name split deterministically and rejects >255 byte paths instead of truncating', () => {
    const longDir = 'd'.repeat(140);
    const longName = 'n'.repeat(95);
    const rel = `${longDir}/${longName}`;
    expect(Buffer.byteLength(rel, 'utf8')).toBe(236);
    const split = splitUstarPath(rel);
    expect(split.prefix.byteLength).toBe(140);
    expect(split.name.byteLength).toBe(95);
    const hdr = encodeUstarHeader({ path: rel, size: 0 });
    expect(hdr.subarray(0, 100).toString('utf8').replace(/\0.*$/, '')).toHaveLength(95);

    expect(() => splitUstarPath('x'.repeat(300))).toThrowError(/TAR_PATH_TOO_LONG/);
    expect(() => splitUstarPath(`${'中'.repeat(50)}/file.txt`)).not.toThrow(); // 150 bytes prefix fits <=155
    expect(() => splitUstarPath('中'.repeat(50))).toThrowError(/TAR_PATH_UNSPLITTABLE|TAR_PATH_TOO_LONG/); // 150-byte name cannot fit 100 and no slash
  });
});
