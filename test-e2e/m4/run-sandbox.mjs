#!/usr/bin/env node
/**
 * External GitLab test-sandbox entrypoint (never runs in default CI / offline verify).
 *
 * Authorization requires ALL of:
 *   1. env WB_GITLAB_SANDBOX=1
 *   2. env WB_GITLAB_SANDBOX_HOST=<gitlab hostname>
 *   3. env WB_GITLAB_SANDBOX_NAMESPACE=<test group namespace, not root/admin>
 *   4. --execute-sandbox CLI flag
 *   5. (For real execution) --project <path-under-namespace> and --repo-dir <disposable local clone>
 *
 * `--dry-run-guards` validates ALL of the above guards + no-merge wrapper + branch prefix offline
 * WITHOUT making any network call (still requires the double-confirmation env + --execute-sandbox).
 *
 * Merge is code-level disabled in every request wrapper below.
 */
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { fileURLToPath, pathToFileURL } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, '..', '..');

export const SANDBOX_BRANCH_PREFIX = 'wb-sandbox/';
export const MERGE_FORBIDDEN_CODE = 'SANDBOX_MERGE_FORBIDDEN';

export function isForbiddenMergeEndpoint(endpoint) {
  const s = String(endpoint ?? '').toLowerCase();
  if (s.includes('/merge') && !s.includes('merge_requests?')) {
    // Check path segments after splitting off query string
    const pathOnly = s.split('?')[0];
    const segs = pathOnly.split('/');
    if (segs.includes('merge')) return true;
  }
  return s.endsWith('/merge') || s.includes('auto_merge');
}

export function enforceSandboxGuards(env = process.env, argv = process.argv.slice(2)) {
  const errors = [];
  if (env.WB_GITLAB_SANDBOX !== '1') errors.push('missing env WB_GITLAB_SANDBOX=1');

  const host = typeof env.WB_GITLAB_SANDBOX_HOST === 'string' ? env.WB_GITLAB_SANDBOX_HOST.trim() : '';
  if (!host) errors.push('missing env WB_GITLAB_SANDBOX_HOST');
  else if (!/^[A-Za-z0-9][A-Za-z0-9.-]*(?::\d+)?$/.test(host) || host === '127.0.0.1' || host === 'localhost') {
    errors.push('WB_GITLAB_SANDBOX_HOST must be a hostname without URL scheme (and not 127.0.0.1/localhost)');
  }

  const namespace = typeof env.WB_GITLAB_SANDBOX_NAMESPACE === 'string' ? env.WB_GITLAB_SANDBOX_NAMESPACE.trim().replace(/^\/+|\/+$/g, '') : '';
  if (!namespace) errors.push('missing env WB_GITLAB_SANDBOX_NAMESPACE');
  else {
    const segs = namespace.split('/');
    const badSeg = segs.some((s) => !s || !/^[A-Za-z0-9_.-]+$/.test(s) || s === '.' || s === '..');
    const lower = namespace.toLowerCase();
    if (badSeg) errors.push('WB_GITLAB_SANDBOX_NAMESPACE must be a clean group path');
    if (lower === 'root' || lower === 'admin' || lower === 'administration') {
      errors.push('WB_GITLAB_SANDBOX_NAMESPACE must be a dedicated test group, not root/admin');
    }
  }

  if (!argv.includes('--execute-sandbox')) {
    errors.push('missing --execute-sandbox flag (double confirmation requires both env and CLI flag)');
  }

  return {
    ok: errors.length === 0,
    errors,
    host,
    namespace,
    branchPrefix: SANDBOX_BRANCH_PREFIX,
  };
}

export function makeSandboxBranch(seed) {
  const clean = String(seed ?? crypto.randomUUID())
    .toLowerCase()
    .replace(/[^a-z0-9-]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 48) || 'run';
  const branch = `${SANDBOX_BRANCH_PREFIX}${clean}`;
  if (!branch.startsWith(SANDBOX_BRANCH_PREFIX)) throw new Error('internal invariant: sandbox branch must start with wb-sandbox/');
  return branch;
}

export function createNoMergeTransport(innerTransport) {
  if (!innerTransport || typeof innerTransport.glabJson !== 'function') {
    throw new Error('createNoMergeTransport requires innerTransport with glabJson');
  }
  const wrapped = {
    async glabJson(opts) {
      const endpoint = opts?.endpoint ?? '';
      const method = String(opts?.method ?? 'GET').toUpperCase();
      const body = opts?.bodyJson ?? {};
      if (isForbiddenMergeEndpoint(endpoint) || body?.state_event === 'merge' || body?.auto_merge === true || method === 'MERGE') {
        const err = new Error(`MERGE is forbidden in GitLab sandbox: ${method} ${endpoint}`);
        err.code = MERGE_FORBIDDEN_CODE;
        throw err;
      }
      return innerTransport.glabJson(opts);
    },
  };
  if (typeof innerTransport.glabPaginatedNdjson === 'function') {
    wrapped.glabPaginatedNdjson = (opts) => innerTransport.glabPaginatedNdjson(opts);
  }
  if (typeof innerTransport.glabUpload === 'function') {
    wrapped.glabUpload = (opts) => innerTransport.glabUpload(opts);
  }
  return wrapped;
}

function parseFlags(argv) {
  const out = { dryRunGuards: false, flags: {} };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === '--dry-run-guards') out.dryRunGuards = true;
    else if (a.startsWith('--')) {
      const eq = a.indexOf('=');
      if (eq > 0) out.flags[a.slice(2, eq)] = a.slice(eq + 1);
      else out.flags[a.slice(2)] = argv[++i];
    }
  }
  return out;
}

export async function runSandboxMain(env = process.env, argv = process.argv.slice(2)) {
  const parsed = parseFlags(argv);
  // --dry-run-guards ALSO requires both confirmations (env + --execute-sandbox) so tests verify the real double lock.
  const guard = enforceSandboxGuards(env, argv);

  if (!guard.ok) {
    return {
      exitCode: 2,
      payload: {
        ok: false,
        refused: true,
        reason: 'double-confirmation / sandbox environment guard rejected execution',
        errors: guard.errors,
        networkCallsMade: 0,
      },
    };
  }

  // Verify merge wrapper blocks merge calls without delegating to inner transport.
  let innerMergeCalls = 0;
  const probeInner = {
    glabJson: async () => {
      innerMergeCalls += 1;
      return {};
    },
  };
  const guardedProbe = createNoMergeTransport(probeInner);
  let mergeBlocked = false;
  try {
    await guardedProbe.glabJson({ method: 'PUT', endpoint: 'projects/1/merge_requests/1/merge', bodyJson: {} });
  } catch (err) {
    mergeBlocked = err && err.code === MERGE_FORBIDDEN_CODE;
  }
  const branch = makeSandboxBranch(String(parsed.flags['run-id'] ?? 'preflight'));
  const branchOk = branch.startsWith(SANDBOX_BRANCH_PREFIX);

  if (!mergeBlocked || innerMergeCalls !== 0 || !branchOk) {
    return {
      exitCode: 1,
      payload: { ok: false, error: 'sandbox merge-ban or branch prefix invariant failed internally', mergeBlocked, innerMergeCalls },
    };
  }

  if (parsed.dryRunGuards) {
    return {
      exitCode: 0,
      payload: {
        ok: true,
        guardsPassed: true,
        dryRunGuardsOnly: true,
        host: guard.host,
        namespace: guard.namespace,
        branchPrefix: SANDBOX_BRANCH_PREFIX,
        sampleBranch: branch,
        mergeDisabled: true,
        mergeBlockedVerified: true,
        networkCallsMade: 0,
      },
    };
  }

  // Real external execution requires explicit project inside test namespace and disposable repo dir.
  const project = String(parsed.flags.project ?? env.WB_GITLAB_SANDBOX_PROJECT ?? '').trim();
  const repoDir = String(parsed.flags['repo-dir'] ?? env.WB_GITLAB_SANDBOX_REPO_DIR ?? '').trim();
  const preErrors = [];
  if (!project || !project.startsWith(`${guard.namespace}/`) || project === `${guard.namespace}/`) {
    preErrors.push(`--project must be a specific project strictly under namespace '${guard.namespace}/'`);
  }
  if (!repoDir || !fs.existsSync(path.join(repoDir, '.git'))) {
    preErrors.push('--repo-dir must point to an existing disposable local git clone');
  }
  if (preErrors.length > 0) {
    return {
      exitCode: 2,
      payload: { ok: false, refused: true, reason: 'sandbox project/repo scope guard rejected', errors: preErrors, networkCallsMade: 0 },
    };
  }

  // Dynamically import built dist modules (built during offline verify / pnpm build).
  const impDist = (rel) => import(pathToFileURL(path.join(REPO_ROOT, rel)).href);
  const { GlabRunner } = await impDist('packages/forge-gitlab/dist/glab-runner.js');
  const { createMrReader } = await impDist('packages/forge-gitlab/dist/mr-read.js');
  const { upsertDraftMr, upsertReportComment, pushBranch } = await impDist('packages/forge-gitlab/dist/mr-write.js');
  const { CiWatchPortAdapter } = await impDist('apps/workbenchd/dist/adapters/ci-watch-port.js');

  const noMergeTransport = createNoMergeTransport(new GlabRunner({ defaultTimeoutMs: 30_000, ratePerSecond: 5 }));

  const targetBranch = env.WB_GITLAB_SANDBOX_TARGET_BRANCH || 'main';
  // Local commit on disposable branch inside explicitly supplied disposable clone
  const { execFileSync } = await import('node:child_process');
  const git = (args) => execFileSync('git', ['-C', repoDir, ...args], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] }).trim();
  git(['checkout', '-B', branch]);
  fs.writeFileSync(path.join(repoDir, '.wb-sandbox-marker'), `sandbox run ${new Date().toISOString()}\n`);
  git(['add', '.wb-sandbox-marker']);
  git(['-c', 'user.name=Workbench Sandbox', '-c', 'user.email=wb-sandbox@localhost', '-c', 'commit.gpgsign=false', 'commit', '-m', `test(sandbox): ${branch}`]);
  const pushRes = await pushBranch({ repoRoot: repoDir, remote: 'origin', branch, allowForceWithLease: false });
  if (!pushRes.ok || pushRes.forcedWithLease) {
    throw new Error(`sandbox push failed policy/fast-forward check: ${JSON.stringify(pushRes)}`);
  }
  const headSha = pushRes.localSha;

  const reader = createMrReader({ transport: noMergeTransport, hostname: guard.host });
  const mrOutcome = await upsertDraftMr({
    project,
    sourceBranch: branch,
    targetBranch,
    title: `[WB Sandbox] ${branch}`,
    description: 'External test sandbox Draft MR (never auto-merged by Workbench).',
    keepDraft: true,
  }, { transport: noMergeTransport, hostname: guard.host });

  const ciPort = new CiWatchPortAdapter({
    transport: noMergeTransport,
    hostname: guard.host,
    project,
    runningIntervalMs: 10_000,
    queuedIntervalMs: 15_000,
  });
  const ciResult = await ciPort.startCiWatch({ project, expectedHeadSha: headSha, headSha, timeoutMs: 30 * 60_000 });

  await upsertReportComment({
    project,
    iid: mrOutcome.iid,
    logicalKey: 'workbench-sandbox-report',
    body: `## Workbench Sandbox Verification\n\nhead: \`${headSha}\`\nCI outcome: **${ciResult.outcome}**\n\n(No merge was performed.)`,
  }, { transport: noMergeTransport, hostname: guard.host });

  if (parsed.flags.screenshot && fs.existsSync(String(parsed.flags.screenshot))) {
    const { uploadMrAttachment } = await impDist('packages/forge-gitlab/dist/uploads.js');
    await uploadMrAttachment({ project, filePath: String(parsed.flags.screenshot), allowSensitive: true }, { transport: { glabUpload: noMergeTransport.glabUpload } });
  }

  const finalMr = await reader.getMergeRequest(project, mrOutcome.iid, { fresh: true });

  return {
    exitCode: 0,
    payload: {
      ok: ciResult.outcome === 'ci_green',
      project,
      mrIid: mrOutcome.iid,
      mrUrl: finalMr.web_url,
      mrState: finalMr.state,
      draft: Boolean(finalMr.draft),
      ciOutcome: ciResult.outcome,
      merged: false,
      mergeCallsMade: innerMergeCalls,
      branch,
    },
  };
}

const isDirect = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isDirect) {
  runSandboxMain(process.env, process.argv.slice(2)).then(
    ({ exitCode, payload }) => {
      if (exitCode === 0) process.stdout.write(JSON.stringify(payload) + '\n');
      else process.stderr.write(JSON.stringify(payload) + '\n');
      process.exitCode = exitCode;
    },
    (err) => {
      process.stderr.write(JSON.stringify({ ok: false, error: err instanceof Error ? err.message : String(err), merged: false }) + '\n');
      process.exitCode = 1;
    },
  );
}
