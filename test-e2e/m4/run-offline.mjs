#!/usr/bin/env node
/**
 * M4 offline E2E acceptance runner (default verify; zero external network, zero real tokens).
 *
 * What it runs:
 *  1. Local stateful fake GitLab REST HTTP server (MR CRUD, notes, discussions, diffs, uploads multipart,
 *     pipelines/jobs, plain-text trace, merge-endpoint trap).
 *  2. Real GlabRunner child processes invoking a local HTTP `glab api` client shim with --hostname enforced.
 *  3. Real local bare/work git repositories and real git pushes (ls-remote fast-forward policy checks).
 *  4. Full daemon startDaemon wiring: GitLabProvider -> GlabRunner -> HTTP, GitLabDeliveryPort, CiWatchPort,
 *     UDS Control RPC and real `wb` CLI subprocess calls.
 *  5. Complete red -> repair push -> green -> Draft MR open/unmerged closed loop, plus real subprocess kill
 *     timeout idempotency tests for MR POST and note POST, screenshot PNG multipart magic byte verification.
 *  6. Isolated Tern plugin typecheck, Luau unit/E2E specs and MR tab real scenario render (when Tern installed).
 *  7. run-sandbox.mjs double-confirmation guard refusal tests and merge-ban self-test (no network).
 */
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync, spawn, spawnSync } from 'node:child_process';
import assert from 'node:assert/strict';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { startFakeGitLabServer } from './fake-gitlab-server.mjs';
import { createNoMergeTransport } from './run-sandbox.mjs';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, '..', '..');
const TMP_PREFIX = 'wb-m4-e2e-run-';
const FAKE_TOKEN = 'fake-offline-e2e-token-not-a-real-secret-123';

const PNG_1X1_BASE64 = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==';
const PNG_MAGIC = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);

function statSnapshot(target) {
  try {
    const st = fs.statSync(target);
    if (!st.isDirectory()) return `file:${st.mtimeMs}:${st.size}:${st.ino}`;
    const entries = fs.readdirSync(target).sort().map((n) => {
      const s = fs.lstatSync(path.join(target, n));
      return `${n}:${s.mtimeMs}:${s.size}`;
    });
    return JSON.stringify({ kind: 'dir', m: st.mtimeMs, entries });
  } catch {
    return 'missing';
  }
}

function git(cwd, args) {
  return execFileSync('git', ['-c', 'user.name=WB M4 E2E', '-c', 'user.email=wb-m4-e2e@test.invalid', '-c', 'commit.gpgsign=false', '-c', 'core.hooksPath=/dev/null', ...args], {
    cwd,
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'pipe'],
    env: { ...process.env, GIT_TERMINAL_PROMPT: '0', GIT_PAGER: 'cat' },
  }).trim();
}

function findTernBinary() {
  const candidates = [
    process.env.WB_TERN_BIN,
    '/Applications/Tern.app/Contents/MacOS/tern',
  ].filter(Boolean);
  for (const c of candidates) {
    try { if (fs.existsSync(c) && fs.statSync(c).isFile()) return c; } catch { /* ignore */ }
  }
  const r = spawnSync('sh', ['-c', 'command -v tern'], { encoding: 'utf8' });
  if (r.status === 0 && r.stdout.trim()) return r.stdout.trim();
  return null;
}

function ensureBuiltDist() {
  const checks = [
    ['apps/workbenchd/dist/composition.js', 'apps/workbenchd/src/composition.ts'],
    ['apps/workbenchd/dist/adapters/ci-watch-port.js', 'apps/workbenchd/src/adapters/ci-watch-port.ts'],
    ['packages/forge-gitlab/dist/glab-runner.js', 'packages/forge-gitlab/src/glab-runner.ts'],
    ['packages/forge-gitlab/dist/provider.js', 'packages/forge-gitlab/src/provider.ts'],
    ['packages/forge-gitlab/dist/mr-write.js', 'packages/forge-gitlab/src/mr-write.ts'],
    ['packages/forge-gitlab/dist/uploads.js', 'packages/forge-gitlab/src/uploads.ts'],
    ['packages/forge-gitlab/dist/ci-watch.js', 'packages/forge-gitlab/src/ci-watch.ts'],
    ['packages/protocol/dist/uds-client.js', 'packages/protocol/src/uds-client.ts'],
    ['apps/wb/dist/bin.js', 'apps/wb/src/bin.ts'],
  ];
  let needBuild = false;
  for (const [distRel, srcRel] of checks) {
    const dp = path.join(REPO_ROOT, distRel);
    const sp = path.join(REPO_ROOT, srcRel);
    if (!fs.existsSync(dp)) { needBuild = true; break; }
    if (fs.existsSync(sp) && fs.statSync(sp).mtimeMs > fs.statSync(dp).mtimeMs + 500) {
      needBuild = true;
      break;
    }
  }
  if (needBuild || process.env.WB_M4_E2E_FORCE_BUILD === '1') {
    process.stderr.write('[m4-e2e] building required workspace packages (dist) before running offline E2E...\n');
    const r = spawnSync('pnpm', ['--filter', '@wb/workbenchd...', '--filter', '@wb/wb...', 'run', 'build'], {
      cwd: REPO_ROOT,
      stdio: 'inherit',
      timeout: 180_000,
      shell: false,
    });
    if (r.status !== 0) throw new Error(`pnpm build for offline E2E failed with exit ${r.status}`);
  }
}

function writeFakeOmp(dir) {
  fs.mkdirSync(dir, { recursive: true });
  const bin = path.join(dir, 'fake-omp');
  const script = [
    '#!/usr/bin/env node',
    'const argv = process.argv.slice(2);',
    "if (argv.includes('--version')) { process.stdout.write('omp/19.8.15\\n'); process.exit(0); }",
    "if (argv[0] === 'session' && argv[1] === 'lease') { process.stdout.write(JSON.stringify({ held: [], unknown: [] }) + '\\n'); process.exit(0); }",
    "process.stdout.write(JSON.stringify({ type: 'ready', protocolVersion: 1 }) + '\\n');",
    "process.stdin.on('end', () => process.exit(0));",
    "process.on('SIGTERM', () => process.exit(0));",
    '',
  ].join('\n');
  fs.writeFileSync(bin, script, { mode: 0o755 });
  fs.chmodSync(bin, 0o755);
  return bin;
}

async function runChildNode(args, options = {}) {
  return new Promise((resolve) => {
    const child = spawn(process.execPath, args, {
      cwd: options.cwd ?? REPO_ROOT,
      env: options.env ?? process.env,
      stdio: ['ignore', 'pipe', 'pipe'],
      shell: false,
    });
    let stdout = '';
    let stderr = '';
    child.stdout.setEncoding('utf8');
    child.stderr.setEncoding('utf8');
    child.stdout.on('data', (d) => { stdout += d; });
    child.stderr.on('data', (d) => { stderr += d; });
    const timer = setTimeout(() => {
      try { child.kill('SIGKILL'); } catch { /* ignore */ }
    }, options.timeoutMs ?? 60_000);
    child.on('close', (code, signal) => {
      clearTimeout(timer);
      resolve({ status: typeof code === 'number' ? code : -1, signal, stdout, stderr });
    });
    child.on('error', (err) => {
      clearTimeout(timer);
      resolve({ status: -1, signal: null, stdout, stderr: String(err.message || err) });
    });
  });
}

function parseJsonOutput(stdout) {
  const s = stdout.trim();
  try { return JSON.parse(s); } catch { /* NDJSON or log prefix */ }
  const lines = s.split('\n').map((l) => l.trim()).filter(Boolean);
  for (let i = lines.length - 1; i >= 0; i -= 1) {
    const l = lines[i];
    if (l.startsWith('{') || l.startsWith('[')) {
      try { return JSON.parse(l); } catch { /* keep trying earlier lines */ }
    }
  }
  // Try slice from first '{'
  const first = s.indexOf('{');
  const last = s.lastIndexOf('}');
  if (first >= 0 && last > first) return JSON.parse(s.slice(first, last + 1));
  throw new Error(`could not parse JSON output: ${s.slice(0, 400)}`);
}

export async function runOffline(options = {}) {
  const startedAt = Date.now();
  ensureBuiltDist();

  const { startDaemon } = await import(pathToFileURL(path.join(REPO_ROOT, 'apps/workbenchd/dist/composition.js')).href);
  const { GlabRunner } = await import(pathToFileURL(path.join(REPO_ROOT, 'packages/forge-gitlab/dist/glab-runner.js')).href);
  const { upsertDraftMr, upsertReportComment } = await import(pathToFileURL(path.join(REPO_ROOT, 'packages/forge-gitlab/dist/mr-write.js')).href);
  const { uploadMrAttachment } = await import(pathToFileURL(path.join(REPO_ROOT, 'packages/forge-gitlab/dist/uploads.js')).href);
  const { UdsClient } = await import(pathToFileURL(path.join(REPO_ROOT, 'packages/protocol/dist/uds-client.js')).href);

  const realHome = os.homedir();
  const realTargets = [
    path.join(realHome, '.workbench'),
    path.join(realHome, '.config', 'glab-cli'),
    path.join(realHome, 'Library', 'Application Support', 'Tern', 'settings.json'),
  ];
  const snapshotsBefore = realTargets.map(statSnapshot);

  const realTmp = fs.realpathSync(os.tmpdir());
  const root = fs.realpathSync(fs.mkdtempSync(path.join(realTmp, TMP_PREFIX)));
  fs.chmodSync(root, 0o700);

  let rt = null;
  let server = null;
  const udsClients = [];
  const ternDetails = {};

  try {
    // ---------------- 1. Git fixture: bare remote + work clone ----------------
    const bareDir = path.join(root, 'origin.git');
    const workDir = path.join(root, 'work');
    fs.mkdirSync(bareDir, { recursive: true });
    fs.mkdirSync(workDir, { recursive: true });
    git(bareDir, ['init', '--bare', '-q', '-b', 'main']);
    git(workDir, ['init', '-q', '-b', 'main']);
    fs.mkdirSync(path.join(workDir, 'src'), { recursive: true });
    fs.writeFileSync(path.join(workDir, 'src', 'stock.js'), 'export const stock = 1;\n');
    fs.writeFileSync(path.join(workDir, 'README.md'), '# E2E stock fixture\n');
    git(workDir, ['add', '.']);
    git(workDir, ['commit', '-q', '-m', 'base: initial stock=1']);
    git(workDir, ['remote', 'add', 'origin', bareDir]);
    git(workDir, ['push', '-q', 'origin', 'main']);
    const baseSha = git(workDir, ['rev-parse', 'HEAD']);

    git(workDir, ['checkout', '-q', '-b', 'wb/e2e-task-1']);
    fs.writeFileSync(path.join(workDir, 'src', 'feature.txt'), 'stock feature work\n');
    git(workDir, ['add', '.']);
    git(workDir, ['commit', '-q', '-m', 'feat: stock feature (still failing stock=1)']);
    const commit1 = git(workDir, ['rev-parse', 'HEAD']);
    git(workDir, ['push', '-q', 'origin', 'wb/e2e-task-1']);

    // ---------------- 2. Fake GitLab HTTP server + real GlabRunner subprocesses ----------------
    server = await startFakeGitLabServer({
      projectPath: 'group/proj',
      projectId: 55,
      baseSha,
      initialHeadSha: commit1,
      targetBranch: 'main',
      bareGitDir: bareDir,
      hangFirstCreateMrMs: 2500,
    });
    server.state.branchHeads.set('wb/e2e-task-1', commit1);

    const shimPath = path.join(HERE, 'glab-http-shim.mjs');
    const shimLogPath = path.join(root, 'glab-shim-calls.jsonl');
    const glabHome = path.join(root, 'fake-glab-home');
    fs.mkdirSync(glabHome, { recursive: true, mode: 0o700 });

    const makeRunner = (defaultTimeoutMs) => new GlabRunner({
      glabBin: process.execPath,
      argsPrefix: [shimPath],
      defaultTimeoutMs,
      ratePerSecond: 200,
      maxConcurrent: 8,
      maxGetTimeoutRetries: 1,
      maxGet5xxRetries: 1,
      envExtra: {
        FAKE_GITLAB_HTTP_BASE: server.apiBaseUrl,
        FAKE_GITLAB_EXPECT_HOSTNAME: server.fakeHost,
        FAKE_GLAB_SHIM_LOG: shimLogPath,
        GITLAB_TOKEN: FAKE_TOKEN,
        GLAB_CONFIG_DIR: path.join(glabHome, 'glab-config'),
        HOME: glabHome,
      },
    });

    const runner = makeRunner(8_000);
    const timeoutRunner = makeRunner(600); // POST timeout at 600ms while server hangs response for 2500ms

    // Scenario A: first MR create POST times out client-side after server created MR; recovered via GET -> PUT (1 MR, 1 POST).
    const mrTimeoutOutcome = await upsertDraftMr({
      project: 'group/proj',
      sourceBranch: 'wb/e2e-task-1',
      targetBranch: 'main',
      title: 'E2E Stock Fix',
      description: 'User hand-written MR description preserved.\n',
      keepDraft: true,
    }, { transport: timeoutRunner, hostname: server.fakeHost });

    assert.equal(mrTimeoutOutcome.recoveredAfterTimeout, true, 'first MR upsert recovered after POST timeout');
    assert.equal(mrTimeoutOutcome.iid, 1);
    assert.equal(server.state.mergeRequests.length, 1, 'exactly 1 MR exists on server after timeout recovery');
    assert.equal(server.stats.createMrPosts, 1, 'POST MR was NOT retried blindly (createMrPosts === 1)');
    assert.equal(server.getMr(1).draft, true);
    assert.equal(server.getMr(1).state, 'opened');

    // ---------------- 3. Start real daemon wired to fake GitLab HTTP transport ----------------
    const wbHome = path.join(root, 'wb-home');
    const fakeOmp = writeFakeOmp(path.join(root, 'fake-bin'));
    const policyAskUserApprovals = [];
    rt = await startDaemon({
      workbenchHome: wbHome,
      ompBinaryPath: fakeOmp,
      m4: {
        transport: runner,
        gitlabProviderDeps: { transport: runner, hostname: server.fakeHost },
        gitlabDeliveryDeps: { hostname: server.fakeHost },
        approvePolicyAskUser: async (decision, req) => {
          policyAskUserApprovals.push({ decision: decision.decision, reasonCode: decision.reasonCode, toolKind: req.toolKind });
          // Offline test pre-approval scope: task Draft MR report/write only (merge/force are never in scope).
          return req.toolKind === 'mr_write' || req.toolKind === 'forge_write';
        },
        ciWatchDeps: {
          project: 55,
          hostname: server.fakeHost,
          runningIntervalMs: 50,
          queuedIntervalMs: 50,
          jitterRatio: 0,
          fetchTraceText: async (jobId) => {
            const r = await fetch(`${server.apiBaseUrl}/projects/55/jobs/${jobId}/trace`);
            if (!r.ok) throw new Error(`fake trace http ${r.status}`);
            return await r.text();
          },
        },
        enableBuiltinPacks: true,
      },
    });

    const project = 'group/proj';
    const mrIid = 1;
    const provider = rt.m4Services.forgeProvider;
    const delivery = rt.m4Services.gitlabDeliveryPort;
    const ciWatch = rt.m4Services.ciWatchPort;

    // Negative policy proof: without approval hook, PolicyEngine ask_user for MR comment fails closed and posts nothing.
    const { GitLabDeliveryPortAdapter } = await import(pathToFileURL(path.join(REPO_ROOT, 'apps/workbenchd/dist/adapters/gitlab-delivery-port.js')).href);
    const failClosedDelivery = new GitLabDeliveryPortAdapter({
      provider,
      policyEngine: { evaluate: () => ({ decision: 'ask_user', reasonCode: 'unmatched_tool_default_ask', ruleId: 'default-fail-closed', matchedSummary: 'ask user' }) },
    });
    const notesBeforeFailClosed = server.getNotes(mrIid).length;
    const failClosedRep = await failClosedDelivery.upsertVerificationReport({ project, mrIid, logicalKey: 'should-not-post', body: 'unapproved' });
    assert.equal(failClosedRep.ok, false, 'ask_user without approval hook must fail closed');
    assert.equal(server.getNotes(mrIid).length, notesBeforeFailClosed, 'policy-blocked report never reached HTTP server');

    // PNG screenshot upload -> real multipart HTTP POST /uploads with binary PNG magic bytes
    const pngPath = path.join(root, 'evidence screenshot.png'); // filename with space exercises safe form encoding
    const pngBytes = Buffer.from(PNG_1X1_BASE64, 'base64');
    assert.deepEqual(pngBytes.subarray(0, 8), PNG_MAGIC, 'fixture PNG starts with PNG signature');
    fs.writeFileSync(pngPath, pngBytes);

    const upload = await uploadMrAttachment({ project, filePath: pngPath, kind: 'image', allowSensitive: true, hostname: server.fakeHost }, { transport: runner });
    assert.ok(upload.markdown.includes('/uploads/'), 'upload markdown extracted from glabUpload JSON response');
    const lastUploadMeta = server.state.uploads[server.state.uploads.length - 1];
    assert.equal(lastUploadMeta.pngMagic, true, 'server parsed PNG magic bytes from binary multipart part');
    assert.equal(lastUploadMeta.bodyContainsPngMagic, true, 'raw multipart HTTP body contains PNG magic bytes');
    assert.equal(lastUploadMeta.byteLength, pngBytes.length, 'binary upload byte length exact (not file path text)');
    assert.equal(server.stats.uploadPosts, 1);

    const rep1 = await delivery.upsertVerificationReport({
      project,
      mrIid,
      logicalKey: 'wb-verify-report',
      reportMarkdown: `## Workbench 验证报告\n\n初始验证发现库存计数失败，附失败截图：\n\n${upload.markdown}\n`,
    });
    assert.equal(rep1.ok, true, `rep1 failed: ${JSON.stringify(rep1)}`);

    // CI Round 1: pipeline on exact head commit1 starts running, fails unit-tests with trace error. Also stale green base pipeline exists.
    server.createPipelineForSha(commit1, 'wb/e2e-task-1', 'fail_once');
    const pipeReqBeforeR1 = server.stats.pipelineListRequests.length;
    const ciRes1 = await ciWatch.startCiWatch({ project, mrIid, expectedHeadSha: commit1, headSha: commit1, timeoutMs: 30_000 });
    const pipeShasR1 = server.stats.pipelineListRequests.slice(pipeReqBeforeR1);
    assert.equal(ciRes1.outcome, 'ci_code_fail', `CI round 1 must be code fail, got ${ciRes1.outcome}: ${ciRes1.summary}`);
    assert.ok(ciRes1.failedJobIds.length >= 1, 'failed job IDs extracted');
    assert.ok(pipeShasR1.length > 0 && pipeShasR1.every((s) => s === commit1), 'CI poll queried pipelines only by exact headSha commit1');
    assert.ok(String(ciRes1.summary).includes('AssertionError: expected stock to equal 2'), 'trace error extracted into CI failure summary');

    // Writer repair -> scoped commit -> safe push to local bare remote -> new MR head & pipeline on server
    fs.writeFileSync(path.join(workDir, 'src', 'stock.js'), 'export const stock = 2;\n');
    const commitRes = await delivery.commitAllIfClean({
      repoRoot: workDir,
      branch: 'wb/e2e-task-1',
      message: 'fix: correct stock count to 2 per failing trace',
    });
    assert.equal(commitRes.ok, true, `commitAllIfClean failed: ${commitRes.error}`);
    assert.equal(commitRes.committed, true);
    const commit2 = commitRes.commitSha;
    assert.ok(commit2 && commit2 !== commit1, 'writer produced a new commit sha');

    const pushRes = await delivery.pushTaskBranch({
      repoRoot: workDir,
      branch: 'wb/e2e-task-1',
      remote: 'origin',
      commitMessage: 'fix: correct stock count to 2 per failing trace',
    });
    assert.equal(pushRes.ok, true, `pushTaskBranch failed: ${pushRes.error}`);
    assert.equal(pushRes.outcome, 'pass');
    const bareBranchSha = git(bareDir, ['rev-parse', 'refs/heads/wb/e2e-task-1']);
    assert.equal(bareBranchSha, commit2, 'local bare remote branch advanced to writer commit via real git push');

    server.seedMrDiffs(1, [
      { old_path: 'src/stock.js', new_path: 'src/stock.js', diff: '@@ -1 +1 @@\n-export const stock = 1;\n+export const stock = 2;\n', new_file: false },
      { old_path: 'src/large.js', new_path: 'src/large.js', diff: '', too_large: true, collapsed: true, new_file: true },
    ]);
    const synced = server.syncBranchFromBare('wb/e2e-task-1', 'pass_after_running');
    assert.equal(synced.sha, commit2, 'fake GitLab observed new MR head sha after push');
    assert.equal(server.getMr(mrIid).sha, commit2);

    // Idempotent re-delivery: MR upsert stays on same MR !1 (1 MR total)
    const mrUpsert2 = await delivery.createOrUpdateDraftMr({
      project,
      sourceBranch: 'wb/e2e-task-1',
      targetBranch: 'main',
      title: 'E2E Stock Fix (repaired)',
      description: 'User hand-written MR description preserved.\n',
      draft: true,
    });
    assert.equal(mrUpsert2.iid, mrIid);
    assert.equal(server.state.mergeRequests.length, 1, 'still exactly 1 MR after repeated createOrUpdateDraftMr');
    assert.ok(server.getMr(1).description.includes('User hand-written MR description preserved.'));

    // 5 consecutive verification report upserts -> exactly 1 note with that logicalKey marker
    for (let i = 1; i <= 5; i += 1) {
      await provider.upsertReportComment({
        project,
        iid: mrIid,
        logicalKey: 'wb-verify-report',
        body: `Report update ${i}\n\n${upload.markdown}`,
      });
    }
    const notesAfter5 = server.getNotes(mrIid).filter((n) => n.body.includes('key=wb-verify-report'));
    assert.equal(notesAfter5.length, 1, '5 repeated report upserts leave exactly 1 marker note');
    assert.ok(notesAfter5[0].body.includes('Report update 5'));
    assert.ok(!notesAfter5[0].body.includes('Report update 4'));

    // Real network timeout recovery on note POST: server creates note then hangs 2.5s, runner kills child at 600ms
    const noteCreatesBefore = server.stats.noteCreates;
    server.triggerNoteCreateHangOnce(2500);
    const timeoutNoteRes = await upsertReportComment(
      { project, iid: mrIid, logicalKey: 'wb-timeout-report', body: 'body surviving timeout retry' },
      { transport: timeoutRunner, hostname: server.fakeHost },
    );
    assert.equal(timeoutNoteRes.created, false, 'timeout-recovered note is updated not re-created');
    assert.equal(timeoutNoteRes.updated, true);
    assert.equal(server.stats.noteCreates - noteCreatesBefore, 1, 'note POST executed exactly once despite timeout');
    const timeoutKeyNotes = server.getNotes(mrIid).filter((n) => n.body.includes('wb-timeout-report'));
    assert.equal(timeoutKeyNotes.length, 1, 'exactly 1 note for timeout-recovered logicalKey');
    assert.ok(timeoutKeyNotes[0].body.includes('body surviving timeout retry'));

    // CI Round 2 on exact new headSha commit2 -> green (with optional allow_failure lint job non-blocking)
    const pipeReqBeforeR2 = server.stats.pipelineListRequests.length;
    const ciRes2 = await ciWatch.startCiWatch({ project, mrIid, expectedHeadSha: commit2, headSha: commit2, timeoutMs: 30_000 });
    const pipeShasR2 = server.stats.pipelineListRequests.slice(pipeReqBeforeR2);
    assert.equal(ciRes2.outcome, 'ci_green', `CI round 2 must be green, got ${ciRes2.outcome}: ${ciRes2.summary}`);
    assert.equal(ciRes2.pipelineSha, commit2, 'settled green pipeline belongs to new headSha commit2');
    assert.equal(ciRes2.status, 'success');
    assert.equal(ciRes2.failedJobIds.length, 0, 'allow_failure lint failure is non-blocking');
    assert.ok(pipeShasR2.every((s) => s === commit2), 'CI round 2 queried only new headSha commit2');

    // Final MR state must stay opened Draft, unmerged, and merge endpoint never touched.
    const finalRawMr = server.getMr(mrIid);
    assert.equal(finalRawMr.state, 'opened', 'remote MR state stays opened (never merged)');
    assert.equal(finalRawMr.draft, true, 'remote MR stays Draft');
    assert.equal(server.stats.mergeAttempts.length, 0, 'merge endpoint 0 calls');
    assert.equal(server.state.mergeRequests.length, 1);

    // ---------------- 4. UDS RPC & real `wb` CLI verification ----------------
    const uds = new UdsClient({ socketPath: rt.socketPath, requestTimeoutMs: 15_000 });
    udsClients.push(uds);
    await uds.connect(5_000);

    const udsMr = await uds.request('mr.get', { project, iid: mrIid });
    assert.equal(udsMr.iid, mrIid);
    assert.equal(udsMr.sha, commit2);
    assert.ok(String(udsMr.title).includes('E2E Stock Fix (repaired)'));
    assert.equal(udsMr.draft, true);

    const udsDiff = await uds.request('mr.listDiff', { project, iid: mrIid });
    assert.equal(udsDiff.kind, 'diff');
    assert.ok(Array.isArray(udsDiff.files) && udsDiff.files.some((f) => f.newPath === 'src/stock.js'));

    const udsPipes = await uds.request('mr.listPipelines', { project, iid: mrIid });
    assert.ok(udsPipes.pipelines.length >= 1 && udsPipes.pipelines[0].sha === commit2);

    const wbBinJs = path.join(REPO_ROOT, 'apps', 'wb', 'dist', 'bin.js');
    const cliBaseEnv = {
      ...process.env,
      WORKBENCH_HOME: path.join(root, 'wb-cli-home'),
      WORKBENCH_CORE_SOCKET: rt.socketPath,
    };
    fs.mkdirSync(cliBaseEnv.WORKBENCH_HOME, { recursive: true });

    const cliView = await runChildNode([wbBinJs, 'mr', 'view', String(mrIid), '--project', project, '--json', '--socket', rt.socketPath, '--no-spawn'], { env: cliBaseEnv, timeoutMs: 20_000 });
    assert.equal(cliView.status, 0, `wb mr view failed: ${cliView.stderr}`);
    const cliViewJson = parseJsonOutput(cliView.stdout);
    assert.equal(cliViewJson.iid, mrIid);

    const cliChecks = await runChildNode([wbBinJs, 'mr', 'checks', String(mrIid), '--project', project, '--json', '--socket', rt.socketPath, '--no-spawn'], { env: cliBaseEnv, timeoutMs: 20_000 });
    assert.equal(cliChecks.status, 0, `wb mr checks failed: ${cliChecks.stderr}`);
    const cliChecksJson = parseJsonOutput(cliChecks.stdout);
    assert.ok(Array.isArray(cliChecksJson.pipelines) && cliChecksJson.pipelines.some((p) => p.sha === commit2 && p.status === 'success'));

    const cliPacks = await runChildNode([wbBinJs, 'pack', 'list', '--json', '--socket', rt.socketPath, '--no-spawn'], { env: cliBaseEnv, timeoutMs: 20_000 });
    assert.equal(cliPacks.status, 0, `wb pack list failed: ${cliPacks.stderr}`);
    assert.ok(cliPacks.stdout.includes('client-scheme') && cliPacks.stdout.includes('client-log'));

    // Shim log proof: real GlabRunner child processes were used with --hostname on every call
    const shimLines = fs.readFileSync(shimLogPath, 'utf8').trim().split('\n').filter(Boolean).map((l) => JSON.parse(l));
    assert.ok(shimLines.length > 20, 'real GlabRunner spawned many shim subprocess invocations');
    assert.ok(shimLines.every((l) => l.hostname === server.fakeHost), '--hostname was passed to every glab invocation');

    // ---------------- 5. run-sandbox.mjs guard tests (no external network) ----------------
    const sandboxScript = path.join(HERE, 'run-sandbox.mjs');
    const cleanSandboxEnv = { ...process.env };
    for (const k of Object.keys(cleanSandboxEnv)) if (k.startsWith('WB_GITLAB_SANDBOX')) delete cleanSandboxEnv[k];

    const sbRefuse1 = await runChildNode([sandboxScript], { env: cleanSandboxEnv, timeoutMs: 10_000 });
    assert.equal(sbRefuse1.status, 2, 'sandbox refuses with no env & no flag (exit 2)');
    assert.equal(parseJsonOutput(sbRefuse1.stderr).refused, true);

    const fullEnv = {
      ...cleanSandboxEnv,
      WB_GITLAB_SANDBOX: '1',
      WB_GITLAB_SANDBOX_HOST: 'gitlab-sandbox.invalid',
      WB_GITLAB_SANDBOX_NAMESPACE: 'workbench-test-sandbox-group',
    };
    const sbRefuseNoFlag = await runChildNode([sandboxScript], { env: fullEnv, timeoutMs: 10_000 });
    assert.equal(sbRefuseNoFlag.status, 2, 'sandbox refuses when env present but --execute-sandbox flag missing');

    const sbRefuseNoEnv = await runChildNode([sandboxScript, '--execute-sandbox'], { env: cleanSandboxEnv, timeoutMs: 10_000 });
    assert.equal(sbRefuseNoEnv.status, 2, 'sandbox refuses when --execute-sandbox present but env missing');

    const rootNsEnv = { ...fullEnv, WB_GITLAB_SANDBOX_NAMESPACE: 'root' };
    const sbRefuseRootNs = await runChildNode([sandboxScript, '--execute-sandbox'], { env: rootNsEnv, timeoutMs: 10_000 });
    assert.equal(sbRefuseRootNs.status, 2, 'sandbox refuses root namespace');

    const sbDryGuards = await runChildNode([sandboxScript, '--dry-run-guards', '--execute-sandbox'], { env: fullEnv, timeoutMs: 10_000 });
    assert.equal(sbDryGuards.status, 0, `sandbox --dry-run-guards with full guards failed: ${sbDryGuards.stderr}`);
    const sbDryJson = parseJsonOutput(sbDryGuards.stdout);
    assert.equal(sbDryJson.guardsPassed, true);
    assert.equal(sbDryJson.mergeDisabled, true);
    assert.equal(sbDryJson.branchPrefix, 'wb-sandbox/');
    assert.equal(sbDryJson.networkCallsMade, 0);

    // Code-level merge ban unit proof
    let innerCalled = 0;
    const noMerge = createNoMergeTransport({ glabJson: async () => { innerCalled += 1; return {}; } });
    await assert.rejects(() => noMerge.glabJson({ method: 'PUT', endpoint: 'projects/1/merge_requests/1/merge', bodyJson: {} }), /MERGE is forbidden/);
    await assert.rejects(() => noMerge.glabJson({ method: 'POST', endpoint: 'projects/1/merge_requests', bodyJson: { auto_merge: true } }), /MERGE is forbidden/);
    assert.equal(innerCalled, 0, 'merge-ban transport blocked requests before inner transport');

    // ---------------- 6. Isolated Tern plugin checks ----------------
    const ternBin = findTernBinary();
    ternDetails.ternBinary = ternBin;
    if (ternBin && options.skipTern !== true) {
      const verifyScript = path.join(REPO_ROOT, 'clients/tern-plugin/scripts/verify.mjs');
      const runVerify = async (args) => {
        const r = await runChildNode([verifyScript, ...args], {
          env: { ...process.env, WB_TERN_BIN: ternBin },
          timeoutMs: 90_000,
        });
        assert.equal(r.status, 0, `verify.mjs ${args.join(' ')} failed:\n${r.stderr}\n${r.stdout.slice(-1000)}`);
        return r;
      };

      await runVerify(['--mode', 'typecheck']);
      ternDetails.typecheck = true;
      for (const spec of ['tests/mr_spec.luau', 'tests/mr_window_spec.luau', path.join(HERE, 'tern_mr_e2e_spec.luau')]) {
        const r = await runVerify(['--unit', spec]);
        assert.ok(r.stdout.includes('unit OK'), `unit spec ${spec} reported OK`);
      }
      ternDetails.unitSpecs = ['mr_spec.luau', 'mr_window_spec.luau', 'tern_mr_e2e_spec.luau'];

      // Real isolated Tern scenario rendering MR tab (5th tab)
      const scenPath = path.join(root, 'm4-mr-tab-scenario.txt');
      fs.writeFileSync(scenPath, [
        'palette "New Mission Control"',
        'key Enter',
        'wait 500',
        'click "button.wb-tab:nth-child(5)"',
        'wait 200',
        'shot mr-tab',
        '',
      ].join('\n'));
      const scenRun = await runVerify(['--scenario', scenPath]);
      assert.ok(scenRun.stdout.includes('scenario OK'), 'isolated Tern scenario rendered MR tab cleanly');
      ternDetails.mrTabScenarioRendered = true;
      ternDetails.isolatedTernEnvUsed = true;
    } else {
      ternDetails.skipped = true;
      ternDetails.reason = 'tern_binary_not_found';
    }

    // ---------------- 7. Real user config/state untouched ----------------
    const snapshotsAfter = realTargets.map(statSnapshot);
    assert.deepEqual(snapshotsAfter, snapshotsBefore, 'real ~/.workbench, glab config and Tern settings unchanged');

    assert.ok(policyAskUserApprovals.length >= 2, 'PolicyEngine ask_user approval hook was actually consulted');
    const finalMrCountCaptured = server.state.mergeRequests.length;
    const createMrPostsTotal = server.stats.createMrPosts;
    assert.equal(createMrPostsTotal, 1, 'only 1 POST create MR happened across entire run (subsequent updates all PUT)');

    // Stop daemon & close server before removing temp dirs
    for (const c of udsClients.splice(0)) {
      try { await c.close(); } catch { /* ignore */ }
    }
    if (rt) {
      await rt.stop({ graceMs: 2_000 });
      rt = null;
    }
    if (server) {
      await server.close();
      server = null;
    }

    const durationMs = Date.now() - startedAt;
    return {
      ok: true,
      offline: true,
      externalNetworkUsed: false,
      realModelCalls: 0,
      mrCount: finalMrCountCaptured,
      mrState: 'opened',
      mrDraft: true,
      mergeAttempts: 0,
      policyAskUserApprovalsCount: policyAskUserApprovals.length,
      policyFailClosedWithoutApprovalVerified: true,
      createMrPostAttemptsDespiteTimeout: createMrPostsTotal,
      reportNoteCountForKey: notesAfter5.length,
      timeoutNotePostAttempts: 1,
      timeoutNoteCountForKey: timeoutKeyNotes.length,
      pngUploadMagicVerified: true,
      ciRound1Outcome: ciRes1.outcome,
      ciFinalOutcome: ciRes2.outcome,
      finalPipelineShaMatchesHead: ciRes2.pipelineSha === commit2,
      headShaChangedAfterRepair: commit2 !== commit1,
      commitsShas: { baseSha, commit1, commit2 },
      shimSubprocessCalls: shimLines.length,
      udsChecks: { mrGet: true, listDiff: true, listPipelines: true },
      wbCli: { mrView: true, mrChecks: true, packList: true },
      sandboxGuards: {
        refuseNoEnvNoFlag: true,
        refuseEnvWithoutFlag: true,
        refuseFlagWithoutEnv: true,
        refuseRootNamespace: true,
        dryRunGuardsPassed: true,
        mergeBlockedCodeLevel: true,
      },
      tern: ternDetails,
      userRealPathsUnchanged: true,
      durationMs,
      sandboxExternalExecution: 'not_run (manual opt-in only)',
    };
  } finally {
    for (const c of udsClients) {
      try { await c.close(); } catch { /* ignore */ }
    }
    if (rt) {
      try { await rt.stop({ graceMs: 2_000 }); } catch { /* ignore */ }
    }
    if (server) {
      try { await server.close(); } catch { /* ignore */ }
    }
    if (fs.existsSync(root)) {
      const realRoot = fs.realpathSync(root);
      if (path.dirname(realRoot) === fs.realpathSync(os.tmpdir()) && path.basename(realRoot).startsWith(TMP_PREFIX)) {
        fs.rmSync(realRoot, { recursive: true, force: true, maxRetries: 3, retryDelay: 50 });
      }
    }
  }
}

const isDirect = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isDirect) {
  runOffline().then(
    (summary) => {
      process.stdout.write(JSON.stringify(summary) + '\n');
      process.exitCode = summary.ok ? 0 : 1;
    },
    (err) => {
      process.stderr.write(JSON.stringify({ ok: false, error: err instanceof Error ? (err.stack ?? err.message) : String(err) }) + '\n');
      process.exitCode = 1;
    },
  );
}
