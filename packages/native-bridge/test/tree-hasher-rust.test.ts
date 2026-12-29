import { describe, it, expect, beforeAll, afterAll, afterEach } from 'vitest';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import {
  computeTreeHashViaRust,
  computeTreeHashWithEngine,
  closeTreeHashPool,
} from '../src/tree-hasher-rust.js';
import { computeTreeHash as computeTreeHashTs } from '../src/tree-hasher-ts.js';

let sidecarBin = '';
const tmpDirs: string[] = [];

function makeTmpDir(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-treehash-test-'));
  const real = fs.realpathSync(d);
  expect(real.startsWith(fs.realpathSync(os.tmpdir()) + path.sep)).toBe(true);
  tmpDirs.push(real);
  return real;
}

function git(cwd: string, args: string[]): string {
  const r = spawnSync('git', args, { cwd, encoding: 'utf8', env: { ...process.env, GIT_TERMINAL_PROMPT: '0' } });
  if (r.status !== 0) throw new Error(`git ${args.join(' ')} failed: ${r.stderr}`);
  return r.stdout.trim();
}

async function makeRichRepo(): Promise<string> {
  const root = makeTmpDir();
  const repo = path.join(root, 'repo');
  fs.mkdirSync(repo);
  git(repo, ['init', '-b', 'main']);
  git(repo, ['config', 'user.email', 't@t.local']);
  git(repo, ['config', 'user.name', 'T']);

  fs.writeFileSync(path.join(repo, 'README.md'), 'initial\n');
  fs.mkdirSync(path.join(repo, 'src/deep'), { recursive: true });
  fs.writeFileSync(path.join(repo, 'src/deep/a.ts'), 'export const a = 1;\n');
  fs.writeFileSync(path.join(repo, 'delete-me.txt'), 'bye\n');
  git(repo, ['add', '-A']);
  git(repo, ['commit', '-m', 'base']);

  // Uncommitted changes, rename, delete, staged new file, symlink, exec bit, CJK, ignored.
  fs.rmSync(path.join(repo, 'delete-me.txt'));
  fs.renameSync(path.join(repo, 'src/deep/a.ts'), path.join(repo, 'src/deep/改名 文件.ts'));
  fs.writeFileSync(path.join(repo, 'unstaged.txt'), 'modified working tree\n');
  fs.writeFileSync(path.join(repo, 'staged.txt'), 'staged content\n');
  git(repo, ['add', 'staged.txt']);
  fs.writeFileSync(path.join(repo, '.gitignore'), '*.log\nnode_modules/\n');
  fs.writeFileSync(path.join(repo, 'noise.log'), 'ignored');
  fs.mkdirSync(path.join(repo, 'node_modules/pkg'), { recursive: true });
  fs.writeFileSync(path.join(repo, 'node_modules/pkg/index.js'), 'ignored module');
  fs.mkdirSync(path.join(repo, 'empty-dir'), { recursive: true });
  fs.chmodSync(path.join(repo, 'unstaged.txt'), 0o755);
  fs.symlinkSync('README.md', path.join(repo, 'link.md'));
  fs.writeFileSync(path.join(repo, '.git', 'extra-internal.dat'), Buffer.alloc(1024, 7));

  return fs.realpathSync(repo);
}

beforeAll(() => {
  const targetDir = path.resolve('.workbench-local/native-target');
  const cargoBin = path.join(os.homedir(), '.cargo', 'bin');
  const res = spawnSync('cargo', ['build', '--manifest-path', path.resolve('native/Cargo.toml'), '-p', 'wb-tree-hash', '--bin', 'wb-tree-hash-sidecar'], {
    encoding: 'utf8',
    env: {
      ...process.env,
      CARGO_TARGET_DIR: targetDir,
      PATH: `${cargoBin}${path.delimiter}${process.env.PATH ?? ''}`,
    },
  });
  if (res.status !== 0) throw new Error(`cargo build wb-tree-hash failed:\n${res.stderr}`);
  sidecarBin = path.join(targetDir, 'debug', 'wb-tree-hash-sidecar');
  expect(fs.existsSync(sidecarBin)).toBe(true);
}, 120_000);

afterAll(async () => {
  await closeTreeHashPool();
});

afterEach(() => {
  while (tmpDirs.length > 0) {
    const d = tmpDirs.pop()!;
    if (!fs.existsSync(d)) continue;
    const real = fs.realpathSync(d);
    expect(real.startsWith(fs.realpathSync(os.tmpdir()) + path.sep)).toBe(true);
    expect(path.basename(real).startsWith('wb-treehash-test-')).toBe(true);
    // Make read-only git object files writable before recursive removal.
    try {
      spawnSync('chmod', ['-R', 'u+w', real], { stdio: 'ignore' });
      fs.rmSync(real, { recursive: true, force: true });
    } catch { /* best effort */ }
  }
});

describe('Rust tree-hasher via sidecar', () => {
  it('matches git write-tree TS reference on rich repo and never touches real .git/index or .git internal files', async () => {
    const repo = await makeRichRepo();
    const indexPath = path.join(repo, '.git', 'index');
    const indexBefore = crypto.createHash('sha256').update(fs.readFileSync(indexPath)).digest('hex');
    const statBefore = fs.statSync(indexPath).mtimeMs;

    const expected = await computeTreeHashTs(repo);
    const rust = await computeTreeHashViaRust(sidecarBin, repo);
    expect(rust.treeOid).toBe(expected.treeOid);
    expect(rust.fileCount).toBe(expected.fileCount);

    // Write more junk inside .git -> hash unchanged.
    fs.writeFileSync(path.join(repo, '.git', 'another-internal.bin'), 'more internal bytes');
    fs.mkdirSync(path.join(repo, '.git', 'custom-sub'), { recursive: true });
    fs.writeFileSync(path.join(repo, '.git', 'custom-sub', 'x'), 'x');
    const afterGitJunk = await computeTreeHashViaRust(sidecarBin, repo);
    expect(afterGitJunk.treeOid).toBe(rust.treeOid);
    expect(afterGitJunk.fileCount).toBe(rust.fileCount);

    const indexAfter = crypto.createHash('sha256').update(fs.readFileSync(indexPath)).digest('hex');
    expect(indexAfter).toBe(indexBefore);
    expect(fs.statSync(indexPath).mtimeMs).toBe(statBefore);

    // Cache-hit repeated call returns identical result.
    const cached = await computeTreeHashViaRust(sidecarBin, repo);
    expect(cached).toEqual(rust);
  });

  it('writeObjects writes complete loose tree+blob objects into repo so git can ls-tree and commit them directly', async () => {
    const repo = await makeRichRepo();
    const out = await computeTreeHashViaRust(sidecarBin, repo, { writeObjects: true, verifyGit: true });
    const ref = await computeTreeHashTs(repo);
    expect(out.treeOid).toBe(ref.treeOid);

    expect(git(repo, ['cat-file', '-t', out.treeOid])).toBe('tree');
    const listing = git(repo, ['ls-tree', '-r', out.treeOid]);
    expect(listing.length).toBeGreaterThan(0);
    expect(listing).toContain('staged.txt');
    expect(listing).toContain('README.md');
    const listingCjk = git(repo, ['-c', 'core.quotePath=false', 'ls-tree', '-r', out.treeOid]);
    expect(listingCjk).toContain('src/deep/改名 文件.ts');
    // Commit the tree object directly -> proves all referenced blob/tree objects exist.
    const commit = git(repo, ['commit-tree', out.treeOid, '-m', 'rust-tree-object-commit']);
    expect(commit.length).toBe(40);
  });

  it('handles linked worktree where .git is a gitdir pointer file', async () => {
    const repo = await makeRichRepo();
    const wtPath = path.join(path.dirname(repo), 'linked-wt');
    git(repo, ['worktree', 'add', '--detach', wtPath, 'HEAD']);
    fs.writeFileSync(path.join(wtPath, 'extra-linked.txt'), 'linked worktree change\n');

    expect(fs.lstatSync(path.join(wtPath, '.git')).isFile()).toBe(true);
    const ts = await computeTreeHashTs(wtPath);
    const rust = await computeTreeHashViaRust(sidecarBin, wtPath, { writeObjects: true });
    expect(rust.treeOid).toBe(ts.treeOid);
    expect(rust.fileCount).toBe(ts.fileCount);
    expect(git(wtPath, ['cat-file', '-t', rust.treeOid])).toBe('tree');
  });

  it('honors WB_NATIVE_ACCELERATION modes (auto falls back, required fails loud, off uses TS only)', async () => {
    const repo = await makeRichRepo();
    const ts = await computeTreeHashTs(repo);

    const autoGood = await computeTreeHashWithEngine(sidecarBin, repo, { env: { WB_NATIVE_ACCELERATION: 'auto' } });
    expect(autoGood._engine).toBe('rust');
    expect(autoGood.treeOid).toBe(ts.treeOid);

    const offBrokenBin = await computeTreeHashWithEngine('/nonexistent/wb-sidecar-off', repo, { env: { WB_NATIVE_ACCELERATION: 'off' } });
    expect(offBrokenBin._engine).toBe('ts-fallback');
    expect(offBrokenBin.treeOid).toBe(ts.treeOid);

    const autoBadBin = await computeTreeHashWithEngine('/nonexistent/wb-sidecar-auto-' + Date.now(), repo, { env: { WB_NATIVE_ACCELERATION: 'auto' } });
    expect(autoBadBin._engine).toBe('ts-fallback');
    expect(autoBadBin.treeOid).toBe(ts.treeOid);

    await expect(
      computeTreeHashWithEngine('/nonexistent/wb-sidecar-req-' + Date.now(), repo, { env: { WB_NATIVE_ACCELERATION: 'required' } }),
    ).rejects.toThrow(/WB_NATIVE_ACCELERATION=required/);
  });
});
