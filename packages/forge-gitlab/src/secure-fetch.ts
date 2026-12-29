import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFile } from 'node:child_process';
import { redactStringPatterns } from '@wb/policy/redact';

const ASKPASS_PREFIX = 'wb-git-askpass-';
const DEFAULT_TIMEOUT_MS = 120_000;
const MAX_GIT_BUFFER = 256 * 1024 * 1024;

export interface AuthRef {
  token?: string | undefined;
  username?: string | undefined;
  fetchUrl?: string | undefined;
  remote?: string | undefined;
  sourceFetchUrl?: string | undefined;
  sourceRemote?: string | undefined;
  tokenEnvVar?: string | undefined;
}

export interface MrMetaForFetch {
  iid: number;
  source_branch?: string | undefined;
  target_branch?: string | undefined;
  sourceBranch?: string | undefined;
  targetBranch?: string | undefined;
  source_project_id?: number | null | undefined;
  target_project_id?: number | null | undefined;
  sourceProjectId?: number | null | undefined;
  targetProjectId?: number | null | undefined;
  sha?: string | undefined;
  headSha?: string | undefined;
  baseSha?: string | undefined;
  diff_refs?: {
    base_sha?: string | undefined;
    head_sha?: string | undefined;
    start_sha?: string | undefined;
  } | null | undefined;
  remote?: string | undefined;
  targetRemote?: string | undefined;
  sourceRemote?: string | undefined;
  targetFetchUrl?: string | undefined;
  sourceFetchUrl?: string | undefined;
  remotes?: Record<string, string> | Array<{ name: string; url: string; projectId?: number }> | undefined;
}

export interface FetchMrObjectsInput {
  repoRoot: string;
  mrMeta: MrMetaForFetch;
  authRef?: AuthRef | string | undefined;
  gitBin?: string | undefined;
  timeoutMs?: number | undefined;
}

export interface FetchedMrShas {
  baseSha: string;
  headSha: string;
  mergeBaseSha: string;
  fetchedHeadRef: string;
  headSource: 'merge_request_ref' | 'source_branch' | 'commit_sha' | 'local';
}

export class SecureFetchError extends Error {
  readonly code: string;
  readonly stderr: string;
  readonly exitCode: number | null;

  constructor(code: string, message: string, options: { stderr?: string; exitCode?: number | null } = {}) {
    super(message);
    this.name = 'SecureFetchError';
    this.code = code;
    this.stderr = options.stderr ?? '';
    this.exitCode = options.exitCode ?? null;
  }
}

export function stripUrlCredentials(url: string): string {
  if (!url) return url;
  let out = url.replace(/^(https?:\/\/)[^/@]+@/i, '$1');
  try {
    if (/^https?:\/\//i.test(out)) {
      const u = new URL(out);
      u.username = '';
      u.password = '';
      u.searchParams.delete('private_token');
      u.searchParams.delete('access_token');
      out = u.toString();
    }
  } catch {
    // keep regex-cleaned value when URL parser rejects a partial string
  }
  return out;
}

export function redactTokenText(text: string, tokens: Array<string | undefined>): string {
  let s = String(text ?? '');
  for (const t of tokens) {
    if (t && t.length >= 3) {
      s = s.split(t).join('<redacted>');
      s = s.split(encodeURIComponent(t)).join('<redacted>');
    }
  }
  s = s.replace(/^(https?:\/\/)[^/@\s]+@/gim, '$1');
  return redactStringPatterns(s);
}

function resolveToken(authRef: FetchMrObjectsInput['authRef']): { token?: string; username?: string } {
  if (typeof authRef === 'string') return { token: authRef };
  if (!authRef) return {};
  const envToken = authRef.tokenEnvVar ? process.env[authRef.tokenEnvVar] : undefined;
  const token = authRef.token ?? envToken;
  return {
    ...(token !== undefined ? { token } : {}),
    ...(authRef.username !== undefined ? { username: authRef.username } : {}),
  };
}

export interface TempAskpassHandle {
  dir: string;
  scriptPath: string;
  env: Record<string, string>;
  cleanup: () => void;
}

export function createTempAskpass(token: string, username = 'oauth2'): TempAskpassHandle {
  const realTmp = fs.realpathSync(os.tmpdir());
  const dir = fs.mkdtempSync(path.join(realTmp, ASKPASS_PREFIX));
  fs.chmodSync(dir, 0o700);
  const scriptPath = path.join(dir, 'askpass.sh');
  const script = [
    '#!/bin/sh',
    'case "$1" in',
    '  *sername*) printf \'%s\\n\' "$WB_ASKPASS_USERNAME" ;;',
    '  *) printf \'%s\\n\' "$WB_ASKPASS_TOKEN" ;;',
    'esac',
    '',
  ].join('\n');
  fs.writeFileSync(scriptPath, script, { mode: 0o700 });
  fs.chmodSync(scriptPath, 0o700);

  let cleaned = false;
  const cleanup = (): void => {
    if (cleaned) return;
    cleaned = true;
    const parentReal = fs.realpathSync(path.dirname(dir));
    const base = path.basename(dir);
    if (parentReal === realTmp && base.startsWith(ASKPASS_PREFIX)) {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  };

  return {
    dir,
    scriptPath,
    env: {
      GIT_ASKPASS: scriptPath,
      SSH_ASKPASS: scriptPath,
      WB_ASKPASS_TOKEN: token,
      WB_ASKPASS_USERNAME: username,
      GIT_TERMINAL_PROMPT: '0',
    },
    cleanup,
  };
}

export interface RunGitResult {
  stdout: string;
  stderr: string;
  exitCode: number;
}

export async function runGit(
  args: string[],
  options: {
    cwd: string;
    gitBin?: string | undefined;
    timeoutMs?: number | undefined;
    env?: Record<string, string | undefined> | undefined;
    secretTokens?: Array<string | undefined> | undefined;
    maxBuffer?: number | undefined;
  },
): Promise<RunGitResult> {
  const gitBin = options.gitBin ?? 'git';
  const baseEnv: Record<string, string | undefined> = {};
  for (const [k, v] of Object.entries(process.env)) {
    if (k === 'GIT_ASKPASS' || k === 'SSH_ASKPASS' || k === 'GIT_CONFIG_PARAMETERS' || k === 'GIT_CONFIG_COUNT') continue;
    if (k.startsWith('GIT_CONFIG_KEY_') || k.startsWith('GIT_CONFIG_VALUE_')) continue;
    baseEnv[k] = v;
  }
  baseEnv.GIT_TERMINAL_PROMPT = '0';
  for (const [k, v] of Object.entries(options.env ?? {})) {
    baseEnv[k] = v;
  }

  return new Promise<RunGitResult>((resolve, reject) => {
    execFile(
      gitBin,
      args,
      {
        cwd: options.cwd,
        env: baseEnv as NodeJS.ProcessEnv,
        timeout: options.timeoutMs ?? DEFAULT_TIMEOUT_MS,
        maxBuffer: options.maxBuffer ?? MAX_GIT_BUFFER,
        encoding: 'utf8',
        windowsHide: true,
      },
      (error, stdout, stderr) => {
        const exitCode = error && typeof error.code === 'number' ? error.code : 0;
        if (error) {
          const tokens = options.secretTokens ?? [];
          const cleanStderr = redactTokenText(String(stderr), tokens);
          const cleanMsg = redactTokenText(error.message, tokens);
          const err = new SecureFetchError('GIT_COMMAND_FAILED', `git ${args[0] ?? ''} failed: ${cleanMsg}\n${cleanStderr}`.trim(), {
            stderr: cleanStderr,
            exitCode: error && typeof error.code === 'number' ? error.code : null,
          });
          reject(err);
          return;
        }
        resolve({ stdout: String(stdout), stderr: String(stderr), exitCode });
      },
    );
  });
}

async function runGitText(
  cwd: string,
  args: string[],
  opts: { gitBin?: string | undefined; timeoutMs?: number | undefined; env?: Record<string, string | undefined> | undefined; secretTokens?: Array<string | undefined> | undefined } = {},
): Promise<string> {
  const res = await runGit(args, { cwd, ...opts });
  return res.stdout.trim();
}

async function commitExists(cwd: string, sha: string, opts: { gitBin?: string | undefined; timeoutMs?: number | undefined; env?: Record<string, string | undefined>; secretTokens?: Array<string | undefined> }): Promise<boolean> {
  if (!sha || !/^[0-9a-fA-F]{4,64}$/.test(sha)) return false;
  try {
    await runGit(['cat-file', '-e', `${sha}^{commit}`], { cwd, ...opts });
    return true;
  } catch {
    return false;
  }
}

function pickRemoteList(mrMeta: MrMetaForFetch): Record<string, string> {
  const out: Record<string, string> = {};
  const r = mrMeta.remotes;
  if (!r) return out;
  if (Array.isArray(r)) {
    for (const item of r) out[item.name] = stripUrlCredentials(item.url);
  } else {
    for (const [k, v] of Object.entries(r)) out[k] = stripUrlCredentials(v);
  }
  return out;
}

function findRemoteByProjectId(remotes: Record<string, string>, projectId: number | null | undefined): string | undefined {
  if (projectId === null || projectId === undefined) return undefined;
  for (const name of Object.keys(remotes)) {
    const re = new RegExp(`(?:projects[=/])${projectId}(?:\\.git)?$`);
    if (re.test(remotes[name])) return name;
  }
  return undefined;
}

export async function fetchMrObjects(input: FetchMrObjectsInput): Promise<FetchedMrShas> {
  const { repoRoot, mrMeta, authRef } = input;
  const iid = mrMeta.iid;
  if (!Number.isInteger(iid) || iid <= 0) {
    throw new SecureFetchError('INVALID_MR_IID', `Invalid MR iid: ${String(iid)}`);
  }

  const gitOptsBase = {
    gitBin: input.gitBin,
    timeoutMs: input.timeoutMs,
  };

  const inside = await runGitText(repoRoot, ['rev-parse', '--is-inside-work-tree'], gitOptsBase);
  if (inside !== 'true') {
    throw new SecureFetchError('NOT_A_GIT_WORKTREE', `repoRoot is not a git work tree: ${repoRoot}`);
  }

  const { token, username } = resolveToken(authRef);
  const secretTokens = token ? [token] : [];
  let askpass: TempAskpassHandle | undefined;
  const baseEnv: Record<string, string> = { GIT_TERMINAL_PROMPT: '0' };
  if (token) {
    askpass = createTempAskpass(token, username ?? 'oauth2');
    Object.assign(baseEnv, askpass.env);
  }
  const gitEnv = { ...baseEnv };
  const gitCallOpts = { ...gitOptsBase, env: gitEnv, secretTokens };

  try {
    const remotesMap = pickRemoteList(mrMeta);
    const existingRemotesRaw = await runGitText(repoRoot, ['remote'], gitCallOpts);
    const existingRemotes = new Set(existingRemotesRaw.split('\n').map((s) => s.trim()).filter(Boolean));

    const normalizeRemoteOrUrl = (candidate: string | undefined): string | undefined => {
      if (!candidate) return undefined;
      if (existingRemotes.has(candidate)) return candidate;
      return stripUrlCredentials(candidate);
    };

    const authObj = typeof authRef === 'object' && authRef !== null ? authRef : undefined;
    const targetSource = normalizeRemoteOrUrl(
      authObj?.remote ??
      mrMeta.targetRemote ??
      mrMeta.remote ??
      authObj?.fetchUrl ??
      mrMeta.targetFetchUrl ??
      'origin',
    ) ?? 'origin';

    const sourceProjectId = mrMeta.source_project_id ?? mrMeta.sourceProjectId ?? undefined;
    const targetProjectId = mrMeta.target_project_id ?? mrMeta.targetProjectId ?? undefined;
    const isFork = sourceProjectId != null && targetProjectId != null && sourceProjectId !== targetProjectId;

    const sourceRemoteFromMap = sourceProjectId != null
      ? findRemoteByProjectId(remotesMap, sourceProjectId) ?? findRemoteByProjectIdFromUrls(remotesMap, sourceProjectId)
      : undefined;

    const sourceTarget = normalizeRemoteOrUrl(
      authObj?.sourceRemote ??
      mrMeta.sourceRemote ??
      (isFork ? mrMeta.sourceFetchUrl ?? authObj?.sourceFetchUrl : undefined) ??
      (isFork ? sourceRemoteFromMap : undefined),
    );

    const sourceBranch = mrMeta.source_branch ?? mrMeta.sourceBranch;
    const targetBranch = mrMeta.target_branch ?? mrMeta.targetBranch;
    const expectedHead = mrMeta.headSha ?? mrMeta.diff_refs?.head_sha ?? mrMeta.sha;
    const baseRefLocal = `refs/wb-mr/${iid}/base`;
    const headRefLocal = `refs/wb-mr/${iid}/head`;
    const mrServerRef = `refs/merge-requests/${iid}/head`;

    const gitCredArgs = ['-c', 'credential.helper=', '-c', 'credential.useHttpPath=true'];

    const doFetch = async (from: string, refspec: string): Promise<boolean> => {
      try {
        await runGit([...gitCredArgs, 'fetch', '--no-tags', from, refspec], { cwd: repoRoot, ...gitCallOpts });
        return true;
      } catch {
        return false;
      }
    };

    let resolvedHeadSha: string | undefined;
    let headSource: FetchedMrShas['headSource'] = 'local';
    let fetchedHeadRef = headRefLocal;

    if (expectedHead && (await commitExists(repoRoot, expectedHead, gitCallOpts))) {
      resolvedHeadSha = (await runGitText(repoRoot, ['rev-parse', `${expectedHead}^{commit}`], gitCallOpts));
      headSource = 'local';
      fetchedHeadRef = resolvedHeadSha;
    }

    if (!resolvedHeadSha) {
      if (isFork && sourceTarget && sourceBranch) {
        const ok = await doFetch(sourceTarget, `+refs/heads/${sourceBranch}:${headRefLocal}`);
        if (ok) {
          const sha = await runGitText(repoRoot, ['rev-parse', `${headRefLocal}^{commit}`], gitCallOpts);
          if (!expectedHead || sha.toLowerCase() === expectedHead.toLowerCase()) {
            resolvedHeadSha = sha;
            headSource = 'source_branch';
          }
        }
      }

      if (!resolvedHeadSha) {
        const ok = await doFetch(targetSource, `+${mrServerRef}:${headRefLocal}`);
        if (ok) {
          resolvedHeadSha = await runGitText(repoRoot, ['rev-parse', `${headRefLocal}^{commit}`], gitCallOpts);
          headSource = 'merge_request_ref';
          fetchedHeadRef = mrServerRef;
        }
      }

      if (!resolvedHeadSha && sourceBranch) {
        const ok = await doFetch(targetSource, `+refs/heads/${sourceBranch}:${headRefLocal}`);
        if (ok) {
          resolvedHeadSha = await runGitText(repoRoot, ['rev-parse', `${headRefLocal}^{commit}`], gitCallOpts);
          headSource = 'source_branch';
          fetchedHeadRef = `refs/heads/${sourceBranch}`;
        }
      }

      if (!resolvedHeadSha && expectedHead) {
        const ok = await doFetch(targetSource, expectedHead);
        if (ok && (await commitExists(repoRoot, expectedHead, gitCallOpts))) {
          resolvedHeadSha = (await runGitText(repoRoot, ['rev-parse', `${expectedHead}^{commit}`], gitCallOpts));
          headSource = 'commit_sha';
          fetchedHeadRef = expectedHead;
        }
      }
    }

    if (!resolvedHeadSha) {
      throw new SecureFetchError('MR_HEAD_FETCH_FAILED', `Failed to fetch MR !${iid} head objects without interactive credentials`, { exitCode: null });
    }

    let baseSha = mrMeta.baseSha ?? mrMeta.diff_refs?.base_sha;
    if (baseSha) {
      if (!(await commitExists(repoRoot, baseSha, gitCallOpts))) {
        baseSha = undefined;
      } else {
        baseSha = await runGitText(repoRoot, ['rev-parse', `${baseSha}^{commit}`], gitCallOpts);
      }
    }

    if (!baseSha) {
      if (!targetBranch) {
        throw new SecureFetchError('MR_BASE_UNKNOWN', `MR !${iid} missing target branch and base sha`);
      }
      const ok = await doFetch(targetSource, `+refs/heads/${targetBranch}:${baseRefLocal}`);
      if (ok) {
        baseSha = await runGitText(repoRoot, ['rev-parse', `${baseRefLocal}^{commit}`], gitCallOpts);
      } else {
        const localCandidates = [`refs/heads/${targetBranch}`, `refs/remotes/${targetSource}/${targetBranch}`];
        for (const cand of localCandidates) {
          try {
            baseSha = await runGitText(repoRoot, ['rev-parse', `${cand}^{commit}`], gitCallOpts);
            break;
          } catch {
            // continue
          }
        }
      }
    }

    if (!baseSha) {
      throw new SecureFetchError('MR_BASE_FETCH_FAILED', `Failed to resolve base sha for MR !${iid}`, { exitCode: null });
    }

    const mergeBaseSha = (await runGitText(repoRoot, ['merge-base', baseSha, resolvedHeadSha], gitCallOpts)).split('\n')[0].trim();
    return {
      baseSha,
      headSha: resolvedHeadSha,
      mergeBaseSha,
      fetchedHeadRef,
      headSource,
    };
  } catch (err) {
    if (err instanceof SecureFetchError) {
      throw new SecureFetchError(err.code, redactTokenText(err.message, secretTokens), { stderr: redactTokenText(err.stderr, secretTokens), exitCode: err.exitCode });
    }
    throw err;
  } finally {
    askpass?.cleanup();
  }
}

function findRemoteByProjectIdFromUrls(remotes: Record<string, string>, projectId: number): string | undefined {
  const needle = String(projectId);
  for (const [name, url] of Object.entries(remotes)) {
    if (url.includes(`/${needle}.git`) || url.endsWith(`/${needle}`)) return name;
  }
  return undefined;
}
