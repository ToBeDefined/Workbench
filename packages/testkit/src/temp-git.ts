import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync } from 'node:child_process';

export interface TempGitRepoOptions {
  prefix?: string;
  files?: Record<string, string>;
  initialBranch?: string;
}

export interface TempGitRepo {
  rootDir: string;
  repoPath: string;
  baseSha: string;
  git(args: string[]): string;
  writeFile(relPath: string, content: string | Buffer): void;
  readFile(relPath: string): string;
  commitAll(message?: string): string;
  cleanup(): void;
}

const ownedRoots = new Set<string>();

/**
 * Creates a one-shot git repository inside a fresh os.tmpdir()/wb-temp-git-* directory with local git config
 * only inside that temp directory. cleanup() removes ONLY that exact mkdtemp root created by this process.
 */
export function makeTempGitRepo(options: TempGitRepoOptions = {}): TempGitRepo {
  const prefix = options.prefix ?? 'wb-temp-git-';
  const tmpReal = fs.realpathSync(os.tmpdir());
  const rootDir = fs.mkdtempSync(path.join(tmpReal, prefix));
  const realRoot = fs.realpathSync(rootDir);
  ownedRoots.add(realRoot);

  const runGit = (args: string[]): string => {
    return execFileSync('git', args, {
      cwd: realRoot,
      encoding: 'utf8',
      env: {
        PATH: process.env.PATH || '/usr/bin:/bin',
        HOME: realRoot,
        GIT_TERMINAL_PROMPT: '0',
        GIT_PAGER: 'cat',
        GIT_CONFIG_NOSYSTEM: '1',
        LANG: 'C',
      },
    }).trim();
  };

  try {
    runGit(['init', '-q', '-b', options.initialBranch ?? 'main']);
    runGit(['config', 'user.name', 'WB TempGit']);
    runGit(['config', 'user.email', 'wb-tempgit@example.invalid']);
    runGit(['config', 'core.autocrlf', 'false']);

    const defaultFiles: Record<string, string> = {
      'README.md': '# WB temp git repo\n',
      'src/example.txt': 'initial content\n',
    };
    const allFiles = { ...defaultFiles, ...(options.files) };
    for (const [rel, content] of Object.entries(allFiles)) {
      const dest = path.resolve(realRoot, rel);
      const check = path.relative(realRoot, dest);
      if (check.startsWith('..') || path.isAbsolute(check) || check.length === 0) {
        throw new Error(`Initial file path escapes temp git repo: ${rel}`);
      }
      fs.mkdirSync(path.dirname(dest), { recursive: true });
      fs.writeFileSync(dest, content);
    }
    runGit(['add', '.']);
    runGit(['commit', '-q', '-m', 'initial']);
    const baseSha = runGit(['rev-parse', 'HEAD']);

    let cleaned = false;
    return {
      rootDir: realRoot,
      repoPath: realRoot,
      baseSha,
      git: runGit,
      writeFile(relPath, content) {
        const dest = path.resolve(realRoot, relPath);
        const rel = path.relative(realRoot, dest);
        if (rel.startsWith('..') || path.isAbsolute(rel)) throw new Error(`writeFile escapes temp repo: ${relPath}`);
        fs.mkdirSync(path.dirname(dest), { recursive: true });
        fs.writeFileSync(dest, content);
      },
      readFile(relPath) {
        return fs.readFileSync(path.join(realRoot, relPath), 'utf8');
      },
      commitAll(message = 'test commit') {
        runGit(['add', '-A']);
        runGit(['commit', '-q', '-m', message]);
        return runGit(['rev-parse', 'HEAD']);
      },
      cleanup() {
        if (cleaned) return;
        cleaned = true;
        const resolved = path.resolve(realRoot);
        const tmpResolved = fs.realpathSync(os.tmpdir());
        // Strict cleanup boundary: must be a child directly inside realpath(os.tmpdir()) AND in our process-owned set.
        if (path.dirname(resolved) !== tmpResolved || !ownedRoots.has(resolved) || !path.basename(resolved).startsWith(prefix)) {
          throw new Error(`Refusing to clean non-owned temp git path: ${resolved}`);
        }
        fs.rmSync(resolved, { recursive: true, force: true });
        ownedRoots.delete(resolved);
      },
    };
  } catch (err) {
    try { fs.rmSync(realRoot, { recursive: true, force: true }); } catch {}
    ownedRoots.delete(realRoot);
    throw err;
  }
}
