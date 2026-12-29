import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { spawn, spawnSync } from 'node:child_process';
import { Readable, Writable } from 'node:stream';
import { createRequire } from 'node:module';
import { fileURLToPath, pathToFileURL } from 'node:url';

export const HERE = path.dirname(fileURLToPath(import.meta.url));
export const REPO_ROOT = path.resolve(HERE, '..', '..');
export const TSX_LOADER = createRequire(path.join(REPO_ROOT, 'package.json')).resolve('tsx');
export const TERN_BIN = process.env.WB_TERN_BIN || process.env.TERN_BIN || '/Applications/Tern.app/Contents/MacOS/tern';

const testkitUrl = (rel) => pathToFileURL(path.join(REPO_ROOT, rel)).href;
const { startIsolatedTern, snapshotDefaultTern, assertDefaultTernUnchanged, fileFingerprint, defaultTernSettingsPath } =
  await import(testkitUrl('packages/testkit/src/tern-isolated.ts'));
const { defaultTernConfigDir } = await import(testkitUrl('packages/testkit/src/tern-cli.ts'));

export { startIsolatedTern, snapshotDefaultTern, assertDefaultTernUnchanged, fileFingerprint, defaultTernSettingsPath, defaultTernConfigDir };

export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

export function shellQuote(s) {
  return `'${String(s).replace(/'/g, `'\\''`)}'`;
}

export function makeWorkspace(scenarioId) {
  const shortCode = String(scenarioId).split('-')[0].replace(/[^a-zA-Z0-9]/g, '').slice(0, 4) || 's';
  const prefix = `wb2-${shortCode}-`;
  const tmpBase = fs.realpathSync('/tmp');
  const raw = fs.mkdtempSync(path.join(tmpBase, prefix));
  const root = fs.realpathSync(raw);
  if (!root.startsWith(tmpBase + path.sep) || !path.basename(root).startsWith(prefix) || root.length > 48) {
    throw new Error(`refusing unsafe or too-long scenario workspace: ${root}`);
  }
  return { root, prefix, tmpBase };
}

export function safeRemoveWorkspace(ws) {
  if (!ws || !ws.root || !fs.existsSync(ws.root)) return;
  const rp = fs.realpathSync(ws.root);
  const tmpBase = fs.realpathSync('/tmp');
  if (!rp.startsWith(tmpBase + path.sep) || !path.basename(rp).startsWith(ws.prefix)) {
    throw new Error(`refusing to delete non-scenario path: ${rp}`);
  }
  fs.rmSync(rp, { recursive: true, force: true });
}

export function writeWrapper({ dir, coreSocket, scenario }) {
  const wrapperPath = path.join(dir, 'wb-wrapper.sh');
  const stderrLogPath = path.join(dir, 'facade-stderr.log');
  const runtimeModule = path.join(HERE, 'facade-runtime.mjs');
  const wbBin = path.join(REPO_ROOT, 'apps/wb/src/bin.ts');
  const lines = [
    '#!/bin/sh',
    `export WB_ACP_FACADE_RUNTIME_MODULE=${shellQuote(runtimeModule)}`,
    `export WB_CORE_TEST_SOCKET=${shellQuote(coreSocket)}`,
    `export WB_REPO_ROOT=${shellQuote(REPO_ROOT)}`,
    `export WB_E2E_SCENARIO=${shellQuote(scenario)}`,
    `exec ${shellQuote(process.execPath)} --conditions=source --import ${shellQuote(TSX_LOADER)} ${shellQuote(wbBin)} acp-facade --core-socket ${shellQuote(coreSocket)} --driver omp-rpc 2>>${shellQuote(stderrLogPath)}`,
    '',
  ];
  fs.writeFileSync(wrapperPath, lines.join('\n'), { mode: 0o700 });
  fs.chmodSync(wrapperPath, 0o700);
  return { wrapperPath, stderrLogPath };
}

export function writeCustomAgentSettings(ternRoot, wrapperPath, scenario) {
  const configDir = path.join(ternRoot, 'config');
  fs.mkdirSync(configDir, { recursive: true, mode: 0o700 });
  fs.writeFileSync(
    path.join(configDir, 'settings.json'),
    JSON.stringify(
      {
        agents: {
          custom: [
            {
              id: 'wb-test',
              name: 'WB Test Facade',
              command: wrapperPath,
              args: ['--scenario', scenario],
              env: {},
            },
          ],
        },
      },
      null,
      2,
    ),
    { mode: 0o600 },
  );
}

export async function startTernAt(ternRoot, wrapperPath, scenario) {
  writeCustomAgentSettings(ternRoot, wrapperPath, scenario);
  return startIsolatedTern({ tmpRoot: ternRoot });
}

export async function waitUntilFn(pred, timeoutMs, label, intervalMs = 70) {
  const start = Date.now();
  let lastErr = null;
  while (Date.now() - start < timeoutMs) {
    try {
      const v = await pred();
      if (v) return v;
    } catch (err) {
      lastErr = err;
    }
    await sleep(intervalMs);
  }
  const extra = lastErr ? ` (last err: ${lastErr instanceof Error ? lastErr.message : String(lastErr)})` : '';
  throw new Error(`waitUntil timed out after ${timeoutMs}ms: ${label}${extra}`);
}

export async function waitCaptureIncludes(h, blockId, needle, timeoutMs = 12_000) {
  let last = '';
  await waitUntilFn(
    async () => {
      last = await h.captureSurfaces(blockId).catch(() => '');
      return last.includes(needle);
    },
    timeoutMs,
    `capture block ${blockId} contains '${needle}' (tail: ${last.slice(-400)})`,
    100,
  );
  return last;
}

export function collectBlockIds(tree) {
  const s = new Set();
  const walk = (o) => {
    if (!o || typeof o !== 'object') return;
    if (typeof o.id === 'number' && o.program !== undefined) s.add(o.id);
    for (const v of Object.values(o)) {
      if (Array.isArray(v)) v.forEach(walk);
      else if (v && typeof v === 'object') walk(v);
    }
  };
  walk(tree);
  return s;
}

export function listProcesses() {
  const r = spawnSync('ps', ['-eo', 'pid,command'], { encoding: 'utf8', timeout: 5000 });
  const out = [];
  for (const line of String(r.stdout || '').split('\n')) {
    const t = line.trim();
    if (!t || !/^\d+\s/.test(t)) continue;
    if (t.includes('ps -eo')) continue;
    const pid = Number(t.match(/^(\d+)/)[1]);
    if (pid === process.pid) continue;
    out.push({ pid, command: t.replace(/^\d+\s+/, '') });
  }
  return out;
}

export function processesReferencing(rootPath) {
  if (!rootPath) return [];
  return listProcesses().filter((p) => p.command.includes(rootPath));
}

let cachedSdk = null;
export async function loadAcpSdk() {
  if (cachedSdk) return cachedSdk;
  const sdkPath = createRequire(path.join(REPO_ROOT, 'packages/acp-facade/package.json')).resolve('@agentclientprotocol/sdk');
  cachedSdk = await import(pathToFileURL(sdkPath).href);
  return cachedSdk;
}

export function spawnOfficialClient({ wrapperPath, args = [], cwd, autoApprove = true }) {
  const child = spawn(wrapperPath, args, {
    stdio: ['pipe', 'pipe', 'pipe'],
    env: { ...process.env },
  });
  let stderr = '';
  child.stderr.on('data', (d) => { stderr += d.toString('utf8'); });
  child.stderr.resume();

  const updates = [];
  const permRequests = [];
  return loadAcpSdk().then(({ client, ndJsonStream }) => {
    const app = client()
      .onNotification('session/update', (ctx) => { updates.push(ctx.params); })
      .onRequest('session/request_permission', (ctx) => {
        permRequests.push(ctx.params);
        if (!autoApprove) return { outcome: { outcome: 'cancelled' } };
        const opts = ctx.params.options || [];
        const allow = opts.find((o) => o.kind === 'allow_once' || o.optionId === 'allow_once') || opts[0];
        return { outcome: { outcome: 'selected', optionId: allow.optionId } };
      });
    const conn = app.connect(ndJsonStream(Writable.toWeb(child.stdin), Readable.toWeb(child.stdout)));

    const closeAndExit = async (timeoutMs = 8000) => {
      try { conn.close(); } catch { /* ignore */ }
      try { child.stdin.end(); } catch { /* ignore */ }
      let timedOut = false;
      let code = child.exitCode;
      if (code === null) {
        const res = await new Promise((resolve) => {
          const timer = setTimeout(() => { timedOut = true; resolve(null); }, timeoutMs);
          child.once('exit', (c) => { clearTimeout(timer); resolve(c); });
        });
        code = res;
      }
      if (timedOut) {
        try { child.kill('SIGTERM'); } catch { /* ignore */ }
        await sleep(300);
        if (child.exitCode === null) { try { child.kill('SIGKILL'); } catch { /* ignore */ } }
      }
      return { code, timedOut, stderr };
    };

    return { child, conn, updates, permRequests, closeAndExit, stderr: () => stderr, cwd };
  });
}

export function textOfUpdates(updates) {
  return updates
    .map((u) => {
      const upd = u && u.update;
      if (!upd) return '';
      if (typeof upd.content === 'string') return upd.content;
      if (upd.content && typeof upd.content.text === 'string') return upd.content.text;
      return '';
    })
    .filter(Boolean)
    .join('');
}

export function sha256File(p) {
  return crypto.createHash('sha256').update(fs.readFileSync(p)).digest('hex');
}

export function snapshotUserTernFiles() {
  const cfgDir = defaultTernConfigDir();
  const settings = fileFingerprint(path.join(cfgDir, 'settings.json'));
  const filesJson = fileFingerprint(path.join(cfgDir, 'files.json'));
  return { configDir: cfgDir, settingsSha256: settings.sha256, settingsMtimeMs: settings.mtimeMs, filesJsonSha256: filesJson.sha256 };
}

export function assertUserTernFilesUnchanged(before) {
  const after = snapshotUserTernFiles();
  if (
    after.settingsSha256 !== before.settingsSha256 ||
    after.settingsMtimeMs !== before.settingsMtimeMs ||
    after.filesJsonSha256 !== before.filesJsonSha256
  ) {
    throw new Error(`User Tern config files changed: before=${JSON.stringify(before)} after=${JSON.stringify(after)}`);
  }
}
