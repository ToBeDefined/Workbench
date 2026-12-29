import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { afterEach, describe, expect, it } from 'vitest';
import {
  computeCompleteMrDiff,
  getFilePatch,
  mrDiffCacheKey,
  MrDiffCache,
  type ApiDiffFileLike,
} from '../src/mr-diff.js';
import { fetchMrObjects } from '../src/secure-fetch.js';
import { sliceFilePatch, splitUnifiedDiffByFile } from '../src/diff-slicer.js';

const TEST_PREFIX = 'wb-glb3-test-';
const tempRoots: string[] = [];
const TEST_TOKEN = 'glpat-SuperSecretToken987654321';

interface FixtureRepo {
  root: string;
  bare: string;
  work: string;
  baseSha: string;
  headSha: string;
  secondHeadSha: string;
  largeFilePath: string;
}

function makeTempDir(): string {
  const realTmp = fs.realpathSync(os.tmpdir());
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(realTmp, TEST_PREFIX)));
  tempRoots.push(dir);
  return dir;
}

function git(cwd: string, args: string[]): string {
  return execFileSync('git', args, {
    cwd,
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'pipe'],
    maxBuffer: 64 * 1024 * 1024,
    env: { ...process.env, GIT_TERMINAL_PROMPT: '0' },
  });
}

function buildFixture(): FixtureRepo {
  const root = makeTempDir();
  const bare = path.join(root, 'origin.git');
  const work = path.join(root, 'work');
  fs.mkdirSync(bare, { recursive: true });
  git(bare, ['init', '--bare', '-b', 'main']);
  git(bare, ['config', 'uploadpack.allowReachableSHA1InWant', 'true']);
  fs.mkdirSync(work);
  git(work, ['init', '-b', 'main']);
  git(work, ['config', 'user.email', 'wb-test@example.invalid']);
  git(work, ['config', 'user.name', 'WB Test']);
  git(work, ['config', 'commit.gpgsign', 'false']);
  git(work, ['remote', 'add', 'origin', bare]);

  fs.writeFileSync(path.join(work, 'README.md'), '# Fixture\nbase line\n');
  fs.writeFileSync(path.join(work, 'old name.txt'), 'rename content\nline two\n');
  fs.writeFileSync(path.join(work, 'binary.bin'), Buffer.from([0, 1, 2, 3, 0, 255, 128, 64]));
  const manyDir = path.join(work, 'many');
  fs.mkdirSync(manyDir);
  for (let i = 0; i < 35; i += 1) {
    fs.writeFileSync(path.join(manyDir, `file-${i}.txt`), `base ${i}\n`);
  }
  git(work, ['add', '.']);
  git(work, ['commit', '-m', 'base']);
  const baseSha = git(work, ['rev-parse', 'HEAD']).trim();
  git(work, ['push', 'origin', 'main']);

  git(work, ['checkout', '-b', 'feature']);
  fs.writeFileSync(path.join(work, 'README.md'), '# Fixture\nbase line\nnew feature line with 中文 🚀\n');
  fs.renameSync(path.join(work, 'old name.txt'), path.join(work, 'new name 中文.txt'));
  fs.writeFileSync(path.join(work, 'new name 中文.txt'), 'rename content\nline two\nadded after rename\n');
  const bin = Buffer.concat([Buffer.from([0, 1, 2, 3, 0, 255, 128, 64]), Buffer.from('binary-added\0\xff'), Buffer.from([9, 8, 7])]);
  fs.writeFileSync(path.join(work, 'binary.bin'), bin);
  fs.writeFileSync(path.join(work, 'added file.txt'), 'brand new\nfile with spaces\n');
  for (let i = 0; i < 35; i += 1) {
    fs.writeFileSync(path.join(manyDir, `file-${i}.txt`), `base ${i}\nfeature update ${i}\n`);
  }

  const largeLines: string[] = [];
  for (let i = 0; i < 9000; i += 1) {
    largeLines.push(`line ${i} 中文内容🚀 padding padding padding padding padding\n`);
  }
  const largeFilePath = 'large file 大文件.txt';
  fs.writeFileSync(path.join(work, largeFilePath), largeLines.join(''));
  git(work, ['add', '-A']);
  git(work, ['commit', '-m', 'feature commit 1']);
  const headSha = git(work, ['rev-parse', 'HEAD']).trim();
  git(work, ['push', 'origin', 'feature']);

  fs.writeFileSync(path.join(work, 'README.md'), '# Fixture\nsecond head line\n');
  git(work, ['add', 'README.md']);
  git(work, ['commit', '-m', 'feature commit 2']);
  const secondHeadSha = git(work, ['rev-parse', 'HEAD']).trim();
  git(work, ['push', 'origin', 'feature']);

  git(bare, ['update-ref', 'refs/merge-requests/1/head', headSha]);
  git(bare, ['update-ref', 'refs/merge-requests/2/head', secondHeadSha]);
  git(work, ['checkout', 'main']);

  return { root, bare, work, baseSha, headSha, secondHeadSha, largeFilePath };
}

afterEach(() => {
  while (tempRoots.length > 0) {
    const dir = tempRoots.pop();
    if (!dir) continue;
    const realTmp = fs.realpathSync(os.tmpdir());
    const realDir = fs.realpathSync(dir);
    if (path.dirname(realDir) === realTmp && path.basename(realDir).startsWith(TEST_PREFIX)) {
      fs.rmSync(realDir, { recursive: true, force: true });
    }
  }
});

describe('M4-GLB-03 complete local MR diff and secure fetch', () => {
  it('fetches MR objects via refs/merge-requests/<iid>/head without writing token to git config or logs', async () => {
    const fx = buildFixture();
    const configBefore = fs.readFileSync(path.join(fx.work, '.git', 'config'), 'utf8');
    const tmpBefore = new Set(fs.readdirSync(fs.realpathSync(os.tmpdir())).filter((n) => n.startsWith('wb-git-askpass-')));

    const fetched = await fetchMrObjects({
      repoRoot: fx.work,
      mrMeta: {
        iid: 1,
        source_branch: 'feature',
        target_branch: 'main',
        diff_refs: { base_sha: fx.baseSha, head_sha: fx.headSha },
      },
      authRef: { token: TEST_TOKEN, fetchUrl: `http://oauth2:${TEST_TOKEN}@127.0.0.1:1/fake.git` },
    });

    expect(fetched.headSha).toBe(fx.headSha);
    expect(fetched.baseSha).toBe(fx.baseSha);
    expect(fetched.mergeBaseSha).toBe(fx.baseSha);

    const configAfter = fs.readFileSync(path.join(fx.work, '.git', 'config'), 'utf8');
    expect(configAfter).toBe(configBefore);
    expect(configAfter).not.toContain(TEST_TOKEN);

    const configList = git(fx.work, ['config', '--list', '--show-origin']);
    expect(configList).not.toContain(TEST_TOKEN);

    const gitDirEntries = fs.readdirSync(path.join(fx.work, '.git'));
    for (const entry of gitDirEntries) {
      const p = path.join(fx.work, '.git', entry);
      if (fs.statSync(p).isFile()) {
        const content = fs.readFileSync(p, 'utf8');
        expect(content).not.toContain(TEST_TOKEN);
      }
    }

    const tmpAfter = fs.readdirSync(fs.realpathSync(os.tmpdir())).filter((n) => n.startsWith('wb-git-askpass-'));
    expect(tmpAfter.sort()).toEqual([...tmpBefore].sort());
  });

  it('fetches fork MR via source branch when configured, falling back to merge-requests ref', async () => {
    const fx = buildFixture();
    const srcBare = path.join(fx.root, 'fork.git');
    fs.mkdirSync(srcBare);
    git(srcBare, ['init', '--bare', '-b', 'main']);
    git(fx.work, ['remote', 'add', 'fork-remote', srcBare]);
    git(fx.work, ['push', 'fork-remote', `${fx.headSha}:refs/heads/fork-feature`]);

    const fetched = await fetchMrObjects({
      repoRoot: fx.work,
      mrMeta: {
        iid: 2,
        source_branch: 'fork-feature',
        target_branch: 'main',
        source_project_id: 42,
        target_project_id: 7,
        diff_refs: { base_sha: fx.baseSha, head_sha: fx.secondHeadSha },
      },
      authRef: { token: TEST_TOKEN },
    });

    expect(fetched.headSha).toBe(fx.secondHeadSha);
    expect(fetched.mergeBaseSha).toBe(fx.baseSha);
    expect(fs.readFileSync(path.join(fx.work, '.git', 'config'), 'utf8')).not.toContain(TEST_TOKEN);
  });

  it('computes complete MR diff when API reports too_large with empty diff, preserving rename and binary patches', async () => {
    const fx = buildFixture();
    const fetched = await fetchMrObjects({
      repoRoot: fx.work,
      mrMeta: { iid: 1, target_branch: 'main', source_branch: 'feature' },
      authRef: { token: TEST_TOKEN },
    });

    const apiDiffFiles: ApiDiffFileLike[] = [
      { old_path: fx.largeFilePath, new_path: fx.largeFilePath, diff: '', too_large: true, collapsed: true },
      { old_path: 'old name.txt', new_path: 'new name 中文.txt', diff: '@@ truncated', collapsed: true, renamed_file: true },
      { old_path: 'binary.bin', new_path: 'binary.bin', diff: '', too_large: true },
    ];

    const diff = await computeCompleteMrDiff({
      repoRoot: fx.work,
      baseSha: fetched.baseSha,
      headSha: fetched.headSha,
      mergeBaseSha: fetched.mergeBaseSha,
      apiDiffFiles,
    });

    expect(diff.complete).toBe(true);
    expect(diff.coverageComplete).toBe(true);
    expect(diff.files.length).toBeGreaterThanOrEqual(40);
    expect(diff.files.every((f) => f.complete)).toBe(true);
    expect(diff.coverage.tooLargeCount).toBe(2);
    expect(diff.coverage.tooLargeFiles).toContain(fx.largeFilePath);
    expect(diff.coverage.recoveredTooLargeFiles).toContain(fx.largeFilePath);
    expect(diff.coverage.recoveredCollapsedFiles).toContain('new name 中文.txt');
    expect(diff.coverage.missingFromLocal).toEqual([]);
    expect(diff.coverage.extraInLocal.length).toBeGreaterThan(30);

    const renameFile = diff.files.find((f) => f.newPath === 'new name 中文.txt');
    expect(renameFile).toBeDefined();
    expect(renameFile?.status).toBe('renamed');
    expect(renameFile?.oldPath).toBe('old name.txt');
    expect(renameFile?.patch).toContain('diff --git a/old name.txt b/new name 中文.txt');

    const binFile = diff.files.find((f) => f.newPath === 'binary.bin');
    expect(binFile?.binary).toBe(true);
    expect(binFile?.patch).toContain('GIT binary patch');

    const largeFile = diff.files.find((f) => f.newPath === fx.largeFilePath);
    expect(largeFile).toBeDefined();
    expect(largeFile!.byteSize).toBeGreaterThan(500 * 1024);
    expect(largeFile!.additions).toBe(9000);
    expect(largeFile!.hunks.length).toBeGreaterThan(0);
    expect(largeFile!.hunkSummary[0]).toContain('@@');
  });

  it('slices oversized file patch by byte offset / cursor with UTF-8 boundary safety and lossless reassembly', async () => {
    const fx = buildFixture();
    const diff = await computeCompleteMrDiff({
      repoRoot: fx.work,
      baseSha: fx.baseSha,
      headSha: fx.headSha,
    });

    const expectedFile = diff.files.find((f) => f.newPath === fx.largeFilePath)!;
    const expectedBuf = Buffer.from(expectedFile.patch, 'utf8');
    let cursor: string | undefined = undefined;
    const collected: Buffer[] = [];
    let pages = 0;
    let finished = false;
    for (let guard = 0; guard < 200 && !finished; guard += 1) {
      const page = getFilePatch({ diff, path: fx.largeFilePath, byteLimit: 50 * 1024, ...(cursor ? { cursor } : {}) });
      expect(page.patch.length).toBeGreaterThan(0);
      expect(page.byteLength).toBeLessThanOrEqual(50 * 1024);
      expect(Buffer.byteLength(page.patch, 'utf8')).toBe(page.byteLength);
      collected.push(Buffer.from(page.patch, 'utf8'));
      pages += 1;
      if (!page.hasMore) {
        expect(page.nextCursor).toBeNull();
        expect(page.done).toBe(true);
        finished = true;
        break;
      }
      expect(page.nextCursor).toBe(String(page.byteOffset + page.byteLength));
      cursor = page.nextCursor!;
    }
    expect(finished).toBe(true);

    expect(pages).toBeGreaterThan(1);
    const joined = Buffer.concat(collected);
    expect(joined.equals(expectedBuf)).toBe(true);

    const firstDefault = getFilePatch({ diff, path: fx.largeFilePath });
    expect(firstDefault.byteLength).toBeLessThanOrEqual(48 * 1024);
    expect(firstDefault.nextCursor).not.toBeNull();

    const byOffset = getFilePatch({ diff, path: fx.largeFilePath, byteOffset: Number(firstDefault.nextCursor), byteLimit: 1024 });
    expect(byOffset.byteOffset).toBe(firstDefault.byteOffset + firstDefault.byteLength);

    expect(() => getFilePatch({ diff, path: 'does-not-exist.ts' })).toThrowError(/not found/);
  });

  it('keeps MR diff cache keys strictly keyed by (baseSha, headSha) tuple', async () => {
    const fx = buildFixture();
    const cache = new MrDiffCache();

    const first = await computeCompleteMrDiff({ repoRoot: fx.work, baseSha: fx.baseSha, headSha: fx.headSha, cache });
    expect(first.cacheKey).toBe(`${fx.baseSha}:${fx.headSha}`);
    expect(mrDiffCacheKey({ baseSha: fx.baseSha, headSha: fx.headSha })).toBe(first.cacheKey);
    expect(cache.get(fx.baseSha, fx.headSha)).toBe(first);
    expect(cache.get(fx.baseSha, fx.secondHeadSha)).toBeUndefined();

    const second = await computeCompleteMrDiff({
      repoRoot: fx.work,
      baseSha: fx.baseSha,
      headSha: fx.secondHeadSha,
      apiDiffFiles: [],
      cache,
    });
    expect(second.headSha).toBe(fx.secondHeadSha);
    expect(second.cacheKey).toBe(`${fx.baseSha}:${fx.secondHeadSha}`);
    expect(second.cacheKey).not.toBe(first.cacheKey);
    expect(second.diffSha256).not.toBe(first.diffSha256);
    expect(cache.size).toBe(2);
    expect(cache.get(first.baseSha, first.headSha)).toBe(first);

    const mapCache = new Map<string, Awaited<ReturnType<typeof computeCompleteMrDiff>>>();
    const m1 = await computeCompleteMrDiff({ repoRoot: fx.work, baseSha: fx.baseSha, headSha: fx.headSha, cache: mapCache });
    const m2 = await computeCompleteMrDiff({ repoRoot: fx.work, baseSha: fx.baseSha, headSha: fx.secondHeadSha, cache: mapCache });
    expect(mapCache.get(`${fx.baseSha}:${fx.headSha}`)).toBe(m1);
    expect(m2.headSha).toBe(fx.secondHeadSha);
  });

  it('splits quoted and space-containing diff headers and computes hunk context summaries', () => {
    const raw = [
      'diff --git "a/dir with space/q\\"uote.txt" "b/dir with space/q\\"uote.txt"',
      'index 1111111..2222222 100644',
      '--- "a/dir with space/q\\"uote.txt"',
      '+++ "b/dir with space/q\\"uote.txt"',
      '@@ -1,2 +1,3 @@ function foo() {',
      ' keep',
      '-old',
      '+new',
      '+extra',
      '',
    ].join('\n');
    const chunks = splitUnifiedDiffByFile(raw);
    expect(chunks).toHaveLength(1);
    const parsed = sliceFilePatch(chunks[0]);
    expect(parsed.newPath).toBe('dir with space/q"uote.txt');
    expect(parsed.oldPath).toBe('dir with space/q"uote.txt');
    expect(parsed.additions).toBe(2);
    expect(parsed.deletions).toBe(1);
    expect(parsed.hunks[0].context).toBe('function foo() {');
    expect(parsed.hunks[0].newLines).toBe(3);
  });
});
