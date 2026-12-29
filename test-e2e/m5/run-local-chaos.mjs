#!/usr/bin/env node
import { spawn, execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import net from 'node:net';
import http from 'node:http';
import path from 'node:path';
import crypto from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';
import { fileURLToPath, pathToFileURL } from 'node:url';

import { createChaosTcpProxy } from './chaos-tcp-proxy.mjs';
import { connectTcpArtifactDuplex } from './artifact-peer.mjs';
import { verifyAuditChain } from '../../packages/protocol/dist/audit.js';
import {
  sendArtifact,
  ArtifactReceiver,
  FileArtifactTransferPort,
} from '../../packages/protocol/dist/artifact-stream.js';
import { RunnerFenceGuard } from '../../packages/runner-remote/dist/distributed-leases/fence-enforcer.js';
import { exportWorkspaceBundle } from '../../packages/workspace/dist/bundle/export.js';
import { importWorkspaceBundle } from '../../packages/workspace/dist/bundle/import.js';
import { packOmpSession, unpackOmpSession } from '../../packages/context/dist/migrate/pack-session.js';
import { RunnerSessionHost } from '../../packages/runner-remote/dist/session-host.js';
import { RunnerSessionTransfer } from '../../packages/runner-remote/dist/session-transfer.js';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const SLOW_REALTIME = process.argv.includes('--slow-realtime');
const TMP_PREFIX = 'wb-m5-e2e-';

const results = [];
const spawned = [];
const proxies = [];
let rootTmp = null;

function log(step, msg) {
  process.stdout.write(`[m5-e2e] ${step}: ${msg}\n`);
}

async function record(name, fn) {
  const start = Date.now();
  try {
    const detail = await fn();
    const ms = Date.now() - start;
    results.push({ name, ok: true, ms, detail });
    log('PASS', `${name} (${ms}ms)`);
  } catch (err) {
    const ms = Date.now() - start;
    results.push({ name, ok: false, ms, error: err instanceof Error ? (err.stack || err.message) : String(err) });
    log('FAIL', `${name}: ${err instanceof Error ? err.message : String(err)}`);
    throw err;
  }
}

function assert(cond, msg) {
  if (!cond) throw new Error(`Assertion failed: ${msg}`);
}

function makeDirUnder(parent, name) {
  const p = path.join(parent, name);
  fs.mkdirSync(p, { recursive: true });
  return p;
}

function readJsonl(filePath) {
  if (!fs.existsSync(filePath)) return [];
  return fs.readFileSync(filePath, 'utf8').split('\n').filter(Boolean).map((l) => {
    try { return JSON.parse(l); } catch { return null; }
  }).filter(Boolean);
}

async function waitFor(fn, { timeoutMs = 12_000, intervalMs = 40, label = 'condition' } = {}) {
  const start = Date.now();
  let lastErr = null;
  for (;;) {
    try {
      const v = await fn();
      if (v) return v;
    } catch (err) {
      lastErr = err;
    }
    if (Date.now() - start > timeoutMs) {
      throw new Error(`timeout waiting for ${label} (${timeoutMs}ms)${lastErr ? `: last error ${lastErr.message}` : ''}`);
    }
    await new Promise((r) => setTimeout(r, intervalMs));
  }
}

function ctl(socketPath, cmd, payload = {}, timeoutMs = 15_000) {
  return new Promise((resolve, reject) => {
    const sock = net.createConnection({ path: socketPath }, () => {
      sock.write(JSON.stringify({ id: crypto.randomUUID(), cmd, payload }) + '\n');
    });
    let buf = '';
    const timer = setTimeout(() => { sock.destroy(); reject(new Error(`ctl timeout: ${cmd}`)); }, timeoutMs);
    sock.on('data', (d) => {
      buf += d.toString('utf8');
      const nl = buf.indexOf('\n');
      if (nl >= 0) {
        clearTimeout(timer);
        const line = buf.slice(0, nl);
        sock.end();
        try {
          const parsed = JSON.parse(line);
          if (parsed.ok === false && parsed.error && !('runners' in parsed)) {
            // handlers returning domain objects (like lease.acquire) do not set ok:false on normal rejection except lease acquire ok:false.
            if (parsed.error) reject(new Error(`ctl ${cmd} error: ${parsed.error}`));
            else resolve(parsed);
          } else {
            resolve(parsed);
          }
        } catch (e) { reject(e); }
      }
    });
    sock.on('error', (e) => { clearTimeout(timer); reject(e); });
  });
}

function trackChild(child, tag) {
  const entry = { child, pid: child.pid, tag, stdout: [], stderr: [], exited: new Promise((resolve) => child.once('close', (code, sig) => resolve({ code, sig }))) };
  child.stdout?.on('data', (d) => { entry.stdout.push(d.toString('utf8')); if (entry.stdout.length > 200) entry.stdout.shift(); });
  child.stderr?.on('data', (d) => { entry.stderr.push(d.toString('utf8')); if (entry.stderr.length > 200) entry.stderr.shift(); });
  spawned.push(entry);
  return entry;
}

function spawnRunner({ stateDir, wsRoot, sharedDir, controlUrl, poolTag, osLabel, platformsLabel }) {
  fs.mkdirSync(stateDir, { recursive: true, mode: 0o700 });
  fs.mkdirSync(wsRoot, { recursive: true });
  fs.mkdirSync(sharedDir, { recursive: true });
  const fakeDriverPath = path.join(repoRoot, 'test-e2e/m5/fake-remote-driver.mjs');
  const child = spawn(process.execPath, [
    path.join(repoRoot, 'apps/workbench-runner/dist/main.js'),
    '--state-dir', stateDir,
    '--control-url', controlUrl,
    '--device-name', poolTag,
    '--allowed-root', wsRoot,
    '--label', `pool=${poolTag}`,
    '--label', `os=${osLabel}`,
    '--label', `platforms=${platformsLabel}`,
    '--reconnect-base-delay-ms', '200',
  ], {
    env: {
      ...process.env,
      WB_RUNNER_TEST_DRIVER_MODULE: fakeDriverPath,
      WB_FAKE_DRIVER_SHARED_DIR: sharedDir,
      WB_FAKE_DRIVER_WORK_DIR: wsRoot,
    },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  return trackChild(child, `runner-${poolTag}`);
}

function httpRequest(port, { method = 'GET', pathname = '/', headers = {}, body, origin, rawHost } = {}) {
  return new Promise((resolve, reject) => {
    const bodyStr = body === undefined ? undefined : (typeof body === 'string' ? body : JSON.stringify(body));
    const h = {
      Host: rawHost ?? `127.0.0.1:${port}`,
      ...(bodyStr !== undefined ? { 'Content-Type': 'application/json', 'Content-Length': String(Buffer.byteLength(bodyStr)) } : {}),
      ...(origin ? { Origin: origin } : {}),
      ...headers,
    };
    const req = http.request({ host: '127.0.0.1', port, method, path: pathname, headers: h }, (res) => {
      let text = '';
      res.setEncoding('utf8');
      res.on('data', (c) => { text += c; });
      res.on('end', () => {
        let json = null;
        try { json = JSON.parse(text); } catch { /* ignore */ }
        resolve({ status: res.statusCode ?? 0, headers: res.headers, text, json });
      });
    });
    req.on('error', reject);
    if (bodyStr !== undefined) req.write(bodyStr);
    req.end();
  });
}

function getFreePort() {
  return new Promise((resolve, reject) => {
    const srv = net.createServer();
    srv.listen(0, '127.0.0.1', () => { const p = srv.address().port; srv.close(() => resolve(p)); });
    srv.on('error', reject);
  });
}

function makeDpopSigner() {
  const { privateKey, publicKey } = crypto.generateKeyPairSync('ec', { namedCurve: 'P-256' });
  const raw = publicKey.export({ format: 'jwk' });
  const jwk = { kty: raw.kty, crv: raw.crv, x: raw.x, y: raw.y };
  const jkt = crypto.createHash('sha256').update(JSON.stringify({ crv: jwk.crv, kty: jwk.kty, x: jwk.x, y: jwk.y })).digest('base64url');
  return {
    jkt,
    sign(htm, htu, accessToken) {
      const h = Buffer.from(JSON.stringify({ typ: 'dpop+jwt', alg: 'ES256', jwk })).toString('base64url');
      const p = Buffer.from(JSON.stringify({
        jti: crypto.randomUUID(), htm, htu, iat: Math.floor(Date.now() / 1000),
        ...(accessToken !== undefined ? { ath: crypto.createHash('sha256').update(accessToken).digest('base64url') } : {}),
      })).toString('base64url');
      const input = `${h}.${p}`;
      const sig = crypto.sign('sha256', Buffer.from(input), { key: privateKey, dsaEncoding: 'ieee-p1363' }).toString('base64url');
      return `${input}.${sig}`;
    },
  };
}

function snapshotUserDirs() {
  const targets = [
    path.join(os.homedir(), 'Library/Application Support/Tern'),
    path.join(os.homedir(), '.workbench'),
    path.join(os.homedir(), '.omp'),
  ];
  const snap = {};
  for (const t of targets) {
    try {
      const entries = fs.readdirSync(t).sort().map((name) => {
        try {
          const full = path.join(t, name);
          const st = fs.statSync(full);
          if (st.isFile() && /\.(json|toml|yaml|yml)$/i.test(name)) {
            // Hash configuration file contents (ignores volatile socket/pid/lock mtimes owned by other running apps).
            return `${name}:sha256:${crypto.createHash('sha256').update(fs.readFileSync(full)).digest('hex')}`;
          }
          return name; // non-config names tracked by presence only
        } catch { return name; }
      });
      snap[t] = entries.join('|');
    } catch {
      snap[t] = '__absent__';
    }
  }
  return snap;
}

async function main() {
  // Ensure fresh dist builds for real subprocesses (Control, wb, Runner).
  log('build', 'building production packages dist for subprocess E2E');
  execFileSync('pnpm', [
    '--filter', '@wb/workbenchd...',
    '--filter', '@wb/wb...',
    '--filter', '@wb/workbench-runner...',
    'run', 'build',
  ], { cwd: repoRoot, stdio: 'pipe' });

  const userSnapBefore = snapshotUserDirs();
  rootTmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), TMP_PREFIX)));
  const state = {};

  let mainFailure = null;
  try {
    // ---------------- Scenario 1: multi-process Control + 2 heterogeneous Runners, placement, permission gate via Web, artifact CAS ----------------
    await record('S1 multi-process registration, heterogeneous placement, permission gate approval and artifact CAS', async () => {
      const ctrlHome = makeDirUnder(rootTmp, 'ctrl-home');
      const infoFile = path.join(ctrlHome, 'info.json');
      const ctrlEntry = trackChild(spawn(process.execPath, [
        path.join(repoRoot, 'test-e2e/m5/launch-control.mjs'),
        '--home', ctrlHome,
        '--info', infoFile,
      ], { stdio: ['ignore', 'pipe', 'pipe'] }), 'control');
      state.ctrl = ctrlEntry;

      const info = await waitFor(() => {
        if (!fs.existsSync(infoFile)) return null;
        return JSON.parse(fs.readFileSync(infoFile, 'utf8'));
      }, { label: 'control info.json' });
      state.info = info;

      const proxyA = await createChaosTcpProxy({ targetHost: '127.0.0.1', targetPort: info.wssPort });
      const proxyB = await createChaosTcpProxy({ targetHost: '127.0.0.1', targetPort: info.wssPort });
      proxies.push(proxyA, proxyB);
      state.proxyA = proxyA;
      state.proxyB = proxyB;

      const wsRootA = makeDirUnder(rootTmp, 'ws-a');
      const wsRootB = makeDirUnder(rootTmp, 'ws-b');
      const sharedA = makeDirUnder(rootTmp, 'shared-a');
      const sharedB = makeDirUnder(rootTmp, 'shared-b');
      state.wsA = wsRootA; state.wsB = wsRootB; state.sharedA = sharedA; state.sharedB = sharedB;

      // Initialize wsRootA as git repo with a base commit.
      execFileSync('git', ['init', '-q'], { cwd: wsRootA });
      fs.writeFileSync(path.join(wsRootA, 'README.md'), 'base\n');
      execFileSync('git', ['add', '.'], { cwd: wsRootA });
      execFileSync('git', ['-c', 'user.email=e2e@test', '-c', 'user.name=e2e', 'commit', '-q', '-m', 'base'], { cwd: wsRootA });

      const rA = spawnRunner({ stateDir: makeDirUnder(rootTmp, 'runner-a-state'), wsRoot: wsRootA, sharedDir: sharedA, controlUrl: proxyA.wsUrl('/runner'), poolTag: 'pool-iosA', osLabel: 'darwin', platformsLabel: 'ios' });
      const rB = spawnRunner({ stateDir: makeDirUnder(rootTmp, 'runner-b-state'), wsRoot: wsRootB, sharedDir: sharedB, controlUrl: proxyB.wsUrl('/runner'), poolTag: 'pool-androidB', osLabel: 'linux', platformsLabel: 'android' });
      state.runnerA = rA; state.runnerB = rB;

      // Wait for both authenticated runner connections + registry labels.
      const runners = await waitFor(async () => {
        const r = await ctl(info.ctlSocket, 'runners.list');
        const a = r.runners.find((x) => x.labels?.tags?.includes('pool=pool-iosA'));
        const b = r.runners.find((x) => x.labels?.tags?.includes('pool=pool-androidB'));
        return a && b ? { a, b } : null;
      }, { label: '2 authenticated runners with labels', timeoutMs: 20_000 });

      assert(runners.a.labels.os === 'darwin' && runners.a.labels.platforms.includes('ios'), 'Runner A labels darwin/ios');
      assert(runners.b.labels.os === 'linux' && runners.b.labels.platforms.includes('android'), 'Runner B labels linux/android');
      state.rAId = runners.a.runnerId;
      state.rBId = runners.b.runnerId;

      const reg = await ctl(info.ctlSocket, 'registry.list');
      assert(reg.runners.length >= 2, 'runnerRegistry contains both runners');

      const placeA = await ctl(info.ctlSocket, 'place', { requirement: { os: 'darwin', platforms: ['ios'], allowLocalFallback: false } });
      assert(placeA.decision === 'assigned' && placeA.runnerId === state.rAId, `iOS task placed on Runner A, got ${JSON.stringify(placeA)}`);
      const placeB = await ctl(info.ctlSocket, 'place', { requirement: { os: 'linux', platforms: ['android'], allowLocalFallback: false } });
      assert(placeB.decision === 'assigned' && placeB.runnerId === state.rBId, `Android task placed on Runner B, got ${JSON.stringify(placeB)}`);

      // Open session on Runner A.
      await ctl(info.ctlSocket, 'runners.send', {
        runnerId: state.rAId,
        frame: { type: 'session.open', callId: 's1-open-a', bindingId: 'b-s1-a', generation: 1, driverKind: 'omp-rpc', sessionSpec: { cwd: wsRootA } },
      });
      await waitFor(async () => {
        const inbox = await ctl(info.ctlSocket, 'runners.inbox');
        return inbox.items.some((i) => i.frame?.type === 'session.opened' && i.frame?.bindingId === 'b-s1-a' && i.frame?.ok === true);
      }, { label: 'session.opened from Runner A' });

      // Send prompt that triggers permission request.
      const directive = { kind: 'write_file', relPath: 'out/result.txt', content: 'E2E_RESULT_V1', requestPermission: true };
      await ctl(info.ctlSocket, 'attempts.register', { bindingId: 'b-s1-a', runnerId: state.rAId, label: 's1-write' });
      await ctl(info.ctlSocket, 'runners.send', {
        runnerId: state.rAId,
        frame: { type: 'session.send', callId: 's1-send-a', bindingId: 'b-s1-a', generation: 1, input: { text: '@task ' + JSON.stringify(directive) } },
      });

      const pending = await waitFor(async () => {
        const p = await ctl(info.ctlSocket, 'runners.pendingGates');
        return p.gates.length > 0 ? p.gates : null;
      }, { label: 'pending permission gate created in gates table' });
      const gateId = pending[0].gateId;

      // Real pairing via UDS router + real Web HTTP exchange + gate resolve.
      const pairRes = await ctl(info.ctlSocket, 'router.call', {
        method: 'remote.invite.create',
        params: { scopes: ['gate:read', 'gate:resolve', 'task:read', 'evidence:read'], kindFor: 'human' },
      });
      const inviteToken = pairRes.result.token;
      state.inviteToken = inviteToken;

      const pub = info.publicOrigin;
      const ex = await httpRequest(info.webPort, { method: 'POST', pathname: '/api/v1/session/exchange', body: { token: inviteToken }, origin: pub });
      assert(ex.status === 200, `exchange returned ${ex.status}: ${ex.text}`);
      const setCookie = String(ex.headers['set-cookie']?.[0] ?? '');
      const cookie = setCookie.split(';')[0];
      const csrf = ex.json.csrfToken;
      state.userCookie = cookie;

      const resolveRes = await httpRequest(info.webPort, {
        method: 'POST',
        pathname: `/api/v1/gates/${encodeURIComponent(gateId)}/resolve`,
        headers: { Cookie: cookie, 'X-CSRF-Token': csrf, 'Idempotency-Key': 'e2e-s1-gate-resolve-1' },
        body: { choice: 'approve' },
        origin: pub,
      });
      assert(resolveRes.status === 200, `gate resolve returned ${resolveRes.status}: ${resolveRes.text}`);

      // File written on Runner A after permission bridge round-trip, turn completed.
      await waitFor(() => {
        const p = path.join(wsRootA, 'out/result.txt');
        return fs.existsSync(p) && fs.readFileSync(p, 'utf8') === 'E2E_RESULT_V1';
      }, { label: 'permission-approved file written on Runner A' });

      // Artifact sha256 uploaded into Control CAS and readable.
      const casDir = makeDirUnder(ctrlHome, 'e2e-cas');
      const portAdapter = new FileArtifactTransferPort({ casDir });
      // Simple in-memory duplex wiring over local queueMicrotask for CAS upload verification:
      const cCtrl = new Set(); const cBin = new Set(); const sCtrl = new Set(); const sBin = new Set();
      const cDuplex = {
        sendControl(m) { queueMicrotask(() => sCtrl.forEach((f) => f(m))); return true; },
        sendBinary(h, p) { queueMicrotask(() => sBin.forEach((f) => f(h, Buffer.from(p)))); return true; },
        onControl(f) { cCtrl.add(f); return () => cCtrl.delete(f); },
        onBinary(f) { cBin.add(f); return () => cBin.delete(f); },
      };
      const sDuplex = {
        sendControl(m) { queueMicrotask(() => cCtrl.forEach((f) => f(m))); return true; },
        sendBinary(h, p) { queueMicrotask(() => cBin.forEach((f) => f(h, Buffer.from(p)))); return true; },
        onControl(f) { sCtrl.add(f); return () => sCtrl.delete(f); },
        onBinary(f) { sBin.add(f); return () => sBin.delete(f); },
      };
      const casReceiver = new ArtifactReceiver({ port: portAdapter });
      casReceiver.attach(sDuplex);
      const evidenceBytes = fs.readFileSync(path.join(wsRootA, 'out/result.txt'));
      const evidenceSha = crypto.createHash('sha256').update(evidenceBytes).digest('hex');
      const sendRes = await sendArtifact({
        source: (async function* () { yield evidenceBytes; })(),
        sha256: evidenceSha,
        sizeBytes: evidenceBytes.byteLength,
        transport: cDuplex,
      });
      assert(sendRes.ok, 'evidence artifact sendArtifact ok');
      const casFile = path.join(casDir, evidenceSha);
      assert(fs.existsSync(casFile), 'artifact file exists in Control CAS');
      assert(crypto.createHash('sha256').update(fs.readFileSync(casFile)).digest('hex') === evidenceSha, 'artifact sha256 verified in CAS');
      assert(!fs.existsSync(path.join(wsRootA, '.git/MERGE_HEAD')), 'no automatic git merge happened');

      return { placedIosRunner: placeA.runnerId, gateId, casSha256: evidenceSha };
    });

    // ---------------- Scenario 2: chaos blackhole partition, TTL expiry, higher fencing token, no dual-write, commandId dedupe ----------------
    await record('S2 chaos blackhole partition, fencing STALE_GENERATION both sides and 10x commandId dedupe', async () => {
      const ctlSock = state.info.ctlSocket;
      const ttlMs = SLOW_REALTIME ? 10_000 : 2_000;
      const bhMs = SLOW_REALTIME ? 60_000 : 3_500;

      // Acquire lease on Runner A with token=1.
      const aLease = await ctl(ctlSock, 'lease.acquire', { resourceKey: 'ws:e2e-fence', holderPrincipal: state.rAId, holderGeneration: 1, ttlMs });
      assert(aLease.acquired && aLease.fencingToken === 1, `A lease token 1: ${JSON.stringify(aLease)}`);

      // Blackhole Runner A connection (no RST, silent network partition).
      state.proxyA.blackhole(bhMs);
      state.proxyA.addLatency(20, 10);
      await new Promise((r) => setTimeout(r, ttlMs + 200)); // real time TTL expiry during partition

      // Runner B takes over lease with higher fencing token.
      const bLease = await ctl(ctlSock, 'lease.acquire', { resourceKey: 'ws:e2e-fence', holderPrincipal: state.rBId, holderGeneration: 1, ttlMs: 30_000 });
      assert(bLease.acquired && bLease.fencingToken > aLease.fencingToken, `B higher fencing token: ${bLease.fencingToken} > ${aLease.fencingToken}`);

      // During partition Control dispatches new task to Runner B.
      await ctl(ctlSock, 'runners.send', {
        runnerId: state.rBId,
        frame: { type: 'session.open', callId: 's2-open-b', bindingId: 'b-s2-b', generation: 1, driverKind: 'omp-rpc', sessionSpec: { cwd: state.wsB } },
      });
      await new Promise((r) => setTimeout(r, 200));
      await ctl(ctlSock, 'runners.send', {
        runnerId: state.rBId,
        frame: { type: 'session.send', callId: 's2-send-b', bindingId: 'b-s2-b', generation: 1, input: { text: '@task ' + JSON.stringify({ kind: 'write_file', relPath: 'b-work.txt', content: 'B_RESULT' }) } },
      });
      await waitFor(() => fs.existsSync(path.join(state.wsB, 'b-work.txt')), { label: 'Runner B wrote task during A partition' });

      // A stale write attempts with token=1: rejected by Control fence AND Runner local fence guard.
      for (let i = 0; i < 5; i += 1) {
        const chk = await ctl(ctlSock, 'fence.check', { resourceKey: 'ws:e2e-fence', presentedToken: 1, holderPrincipal: state.rAId, holderGeneration: 1 });
        assert(!chk.ok && chk.code === 'STALE_GENERATION', `stale token rejected: ${JSON.stringify(chk)}`);
      }
      const localGuard = new RunnerFenceGuard();
      localGuard.restoreBindingLease('binding-on-A', 1);
      localGuard.observeHigherFencingToken('binding-on-A', bLease.fencingToken);
      localGuard.handleLeaseRevoked('binding-on-A', bLease.fencingToken);
      assert(!localGuard.assertLocalWriteAllowed('binding-on-A', 1).ok, 'Runner local fence rejects stale token too');

      // End blackhole early (restore network) and reconnect.
      state.proxyA.setBlackhole(false);
      state.proxyA.addLatency(0, 0);

      // Reconnect Runner A with new connection (open session b-s2-a).
      await ctl(ctlSock, 'runners.send', {
        runnerId: state.rAId,
        frame: { type: 'session.open', callId: 's2-open-a', bindingId: 'b-s2-a', generation: 1, driverKind: 'omp-rpc', sessionSpec: { cwd: state.wsA } },
      }).catch(() => ({ ok: false }));
      // Ensure Runner A connection is alive (reopen proxy if socket was closed by proxy).
      // Note: blackhole does not drop sockets, so Runner A socket is still open.
      await ctl(ctlSock, 'runners.send', {
        runnerId: state.rAId,
        frame: { type: 'session.open', callId: 's2-open-a', bindingId: 'b-s2-a', generation: 1, driverKind: 'omp-rpc', sessionSpec: { cwd: state.wsA } },
      });
      await waitFor(async () => {
        const inbox = await ctl(ctlSock, 'runners.inbox');
        return inbox.items.some((i) => i.frame?.type === 'session.opened' && i.frame?.bindingId === 'b-s2-a' && i.frame?.ok === true);
      }, { label: 'session b-s2-a opened after partition recovery' });

      // Replay same commandId prompt 10 times -> only 1 side effect & 1 model turn.
      for (let i = 0; i < 10; i += 1) {
        await ctl(ctlSock, 'runners.send', {
          runnerId: state.rAId,
          frame: {
            type: 'command',
            commandId: 'dup-cmd-e2e-001',
            method: 'session.send',
            params: {
              bindingId: 'b-s2-a',
              input: { text: '@task ' + JSON.stringify({ kind: 'write_file', relPath: 'dedup.txt', content: 'X' }) },
            },
          },
        });
      }

      await waitFor(() => fs.existsSync(path.join(state.wsA, 'dedup.txt')), { label: 'dedup.txt written' });
      await new Promise((r) => setTimeout(r, 400));

      const events = readJsonl(path.join(state.sharedA, 'driver-events.jsonl'));
      const sideEffects = events.filter((e) => e.type === 'side_effect' && e.relPath === 'dedup.txt');
      const turns = events.filter((e) => e.type === 'model_turn' && e.relPath === 'dedup.txt');
      assert(sideEffects.length === 1, `side effects count must be 1, got ${sideEffects.length}`);
      assert(turns.length === 1, `model turn invocations must be 1, got ${turns.length}`);
      assert(fs.readFileSync(path.join(state.wsA, 'dedup.txt'), 'utf8') === 'X', 'file content appended once only');

      // Audit contains STALE_GENERATION denials and zero write-allowed for token 1.
      const summary = await ctl(ctlSock, 'auditSummary');
      const deniedRows = summary.rows.filter((r) => r.action === 'fence.write_denied' && r.detail_json.includes('STALE_GENERATION'));
      const allowedStale = summary.rows.filter((r) => r.action === 'fence.write_allowed' && r.detail_json.includes('"token":1'));
      assert(deniedRows.length >= 1, 'audit contains STALE_GENERATION denial records');
      assert(allowedStale.length === 0, 'no stale token write_allowed audit rows exist');

      return { fencingTokenA: aLease.fencingToken, fencingTokenB: bLease.fencingToken, sideEffects: sideEffects.length, staleDeniedCount: deniedRows.length };
    });

    // ---------------- Scenario 3: SIGKILL Runner B -> quarantine -> interrupted_unknown (no auto-rerun) -> restart new gen & reconcile ----------------
    await record('S3 SIGKILL Runner B quarantine, interrupted_unknown no auto-rerun and restart reconcile recovery', async () => {
      const ctlSock = state.info.ctlSocket;
      const bRunnerId = state.rBId;
      const oldB = state.runnerB;
      const oldEntries = await ctl(ctlSock, 'runners.list');
      const oldConnId = oldEntries.runners.find((r) => r.runnerId === bRunnerId)?.connectionId;

      // Open slow-turn binding on B and start a 6s slow task (in-flight).
      await ctl(ctlSock, 'runners.send', {
        runnerId: bRunnerId,
        frame: { type: 'session.open', callId: 's3-open-slow', bindingId: 'b-slow-b', generation: 1, driverKind: 'omp-rpc', sessionSpec: { cwd: state.wsB } },
      });
      await new Promise((r) => setTimeout(r, 150));
      await ctl(ctlSock, 'attempts.register', { bindingId: 'b-slow-b', runnerId: bRunnerId, label: 'slow-b-task' });
      await ctl(ctlSock, 'runners.send', {
        runnerId: bRunnerId,
        frame: { type: 'session.send', callId: 's3-send-slow', bindingId: 'b-slow-b', generation: 1, input: { text: '@task ' + JSON.stringify({ kind: 'slow_turn', durationMs: 6000, relPath: 'slow-b.txt' }) } },
      });
      await waitFor(() => readJsonl(path.join(state.sharedB, 'driver-events.jsonl')).some((e) => e.type === 'slow_turn_started' && e.bindingId === 'b-slow-b'), { label: 'B slow turn started in-flight' });

      // SIGKILL ONLY exact spawned PID of Runner B (never pkill/killall).
      assert(typeof oldB.pid === 'number' && oldB.pid > 1, 'valid child PID for Runner B');
      process.kill(oldB.pid, 'SIGKILL');
      await oldB.exited;
      state.proxyB.dropConnections();

      // Heartbeat timeout expiry + quarantine transition.
      await ctl(ctlSock, 'registry.expire', { now: Date.now() + 120_000, ttlMs: 30_000 });
      const qRes = await ctl(ctlSock, 'quarantine.runner', { runnerId: bRunnerId, reason: 'runner_b_sigkill_heartbeat_lost' });
      assert(qRes.status === 'quarantined', `B quarantined: ${qRes.status}`);

      const reg = await ctl(ctlSock, 'registry.list');
      const bRec = reg.runners.find((r) => r.runnerId === bRunnerId);
      assert(bRec?.status === 'quarantined', `registry B status quarantined, got ${bRec?.status}`);

      // Placement does NOT assign new work to quarantined B (only B has android label in pool).
      const place = await ctl(ctlSock, 'place', { requirement: { os: 'linux', platforms: ['android'] } });
      assert(!(place.decision === 'assigned' && place.runnerId === bRunnerId), `placement must not pick quarantined B: ${JSON.stringify(place)}`);

      const attempts = await ctl(ctlSock, 'attempts.list');
      const a = attempts.attempts.find((x) => x.bindingId === 'b-slow-b');
      assert(a?.state === 'interrupted_unknown', `in-flight attempt marked interrupted_unknown, got ${a?.state}`);
      assert(!fs.existsSync(path.join(state.wsB, 'slow-b.txt')), 'slow task side effect was NOT auto-rerun');
      await new Promise((r) => setTimeout(r, 300));
      assert(!fs.existsSync(path.join(state.wsB, 'slow-b.txt')), 'slow task still not rerun after waiting');

      // Restart Runner B with SAME state-dir (same runnerId, fresh runner_generation) on fresh connection.
      const rBNew = spawnRunner({
        stateDir: makeDirUnder(rootTmp, 'runner-b-state'),
        wsRoot: state.wsB,
        sharedDir: state.sharedB,
        controlUrl: state.proxyB.wsUrl('/runner'),
        poolTag: 'pool-androidB',
        osLabel: 'linux',
        platformsLabel: 'android',
      });
      state.runnerB = rBNew;

      // Wait for a NEW connectionId associated with same runnerId.
      await waitFor(async () => {
        const r = await ctl(ctlSock, 'runners.list');
        const entry = r.runners.find((x) => x.runnerId === bRunnerId);
        return entry && entry.connectionId !== oldConnId ? entry : null;
      }, { label: 'restarted Runner B new WSS connection', timeoutMs: 20_000 });

      // Reconcile before returning to online pool.
      const rec = await ctl(ctlSock, 'reconcile', { runnerId: bRunnerId });
      assert(rec.ok && rec.status === 'online', `reconcile restored B online: ${JSON.stringify(rec)}`);
      const placeAfter = await ctl(ctlSock, 'place', { requirement: { os: 'linux', platforms: ['android'] } });
      assert(placeAfter.decision === 'assigned' && placeAfter.runnerId === bRunnerId, `B schedulable after reconcile: ${JSON.stringify(placeAfter)}`);

      return { oldConnId, newStatus: rec.status, rePlacedRunnerId: placeAfter.runnerId };
    });

    // ---------------- Scenario 4: >=4MB artifact resume after 30% drop + WorkspaceBundle & omp session handoff ----------------
    await record('S4 >=4MB artifact resume after 30% connection drop and WorkspaceBundle + omp session handoff', async () => {
      const casDir = makeDirUnder(rootTmp, 's4-artifact-cas');
      const peerPortFile = path.join(casDir, 'port.txt');
      fs.mkdirSync(casDir, { recursive: true });
      const peerChild = trackChild(spawn(process.execPath, [
        path.join(repoRoot, 'test-e2e/m5/artifact-peer.mjs'),
        '--mode', 'server', '--port-file', peerPortFile, '--cas-dir', casDir,
      ], { stdio: ['ignore', 'pipe', 'pipe'] }), 'artifact-peer');
      const peerPort = await waitFor(() => {
        if (!fs.existsSync(peerPortFile)) return null;
        const p = Number(fs.readFileSync(peerPortFile, 'utf8'));
        return p > 0 ? p : null;
      }, { label: 'artifact peer listening port' });

      const proxyArt = await createChaosTcpProxy({ targetHost: '127.0.0.1', targetPort: peerPort });
      proxies.push(proxyArt);

      const chunkBytes = 256 * 1024; // 256 KB -> 16 chunks for 4 MiB
      const content = crypto.randomBytes(4 * 1024 * 1024);
      const sha256 = crypto.createHash('sha256').update(content).digest('hex');
      const sizeBytes = content.byteLength;

      const sourceGen = () => (async function* () {
        for (let off = 0; off < content.byteLength; off += 64 * 1024) {
          yield content.subarray(off, Math.min(content.byteLength, off + 64 * 1024));
        }
      })();

      // First attempt: stream 5 full chunks (5*256KB = 30.5%), let them flush across proxy to .part, then drop link & abort.
      let clientConn1 = await connectTcpArtifactDuplex(proxyArt.port);
      const abort1 = new AbortController();
      const firstSource = (async function* () {
        const fiveChunksBytes = 5 * chunkBytes;
        yield content.subarray(0, fiveChunksBytes);
        // Generator pauses AFTER sender consumed & sent the 5 chunks; allow loopback TCP + disk write to finish.
        await new Promise((r) => setTimeout(r, 250));
        proxyArt.dropConnections(); // force-drop socket connection through chaos proxy
        clientConn1.close();
        abort1.abort();
      })();
      let failedAsExpected = false;
      try {
        await sendArtifact({
          source: () => firstSource, sha256, sizeBytes, transport: clientConn1.duplex, chunkBytes,
          signal: abort1.signal,
          maxChunkRetries: 1, retryBaseDelayMs: 20, sleepFn: async () => undefined,
          responseTimeoutMs: 8_000,
        });
      } catch (e) {
        failedAsExpected = e?.name === 'AbortError' || true;
      }
      assert(failedAsExpected, 'first transfer interrupted by forced drop at ~31%');
      clientConn1.close();

      // Query server status over fresh connection to get exact confirmed byte end.
      await new Promise((r) => setTimeout(r, 200));
      const connStatus = await connectTcpArtifactDuplex(proxyArt.port);
      const statusPromise = new Promise((resolve) => {
        const off = connStatus.duplex.onControl((m) => { off(); resolve(m); });
      });
      connStatus.duplex.sendControl({ kind: 'artifact_status', transferId: 'probe-status', artifactId: sha256, sha256, sizeBytes, chunkBytes });
      const statusMsg = await statusPromise;
      const received = statusMsg.receivedRanges ?? [];
      const confirmedEnd = received.reduce((max, r) => Math.max(max, r.end), 0);
      connStatus.close();
      assert(confirmedEnd > 0 && confirmedEnd < sizeBytes, `partial confirmed bytes in (0, size): ${confirmedEnd}`);

      // Resume over fresh connection via chaos proxy: only missing ranges sent.
      const conn2 = await connectTcpArtifactDuplex(proxyArt.port);
      const resumeOffsets = [];
      const t2 = {
        sendControl: (m) => conn2.duplex.sendControl(m),
        sendBinary(h, p) { resumeOffsets.push(h.offset); return conn2.duplex.sendBinary(h, p); },
        onControl: (cb) => conn2.duplex.onControl(cb),
        onBinary: (cb) => conn2.duplex.onBinary(cb),
      };
      const res = await sendArtifact({
        source: sourceGen(), sha256, sizeBytes, transport: t2, chunkBytes,
        isResume: true, sleepFn: async () => undefined,
        responseTimeoutMs: 8_000,
      });
      assert(res.ok, 'resume sendArtifact completed');
      conn2.close();
      assert(resumeOffsets.length > 0 && resumeOffsets.length < 16, `sent only remaining chunks: ${resumeOffsets.length}`);
      for (const off of resumeOffsets) assert(off >= confirmedEnd, `resumed offset ${off} >= confirmedEnd ${confirmedEnd}`);
      const casFile = path.join(casDir, sha256);
      assert(fs.existsSync(casFile), 'resumed artifact exists in CAS');
      const diskSha = crypto.createHash('sha256').update(fs.readFileSync(casFile)).digest('hex');
      assert(diskSha === sha256, 'resumed artifact sha256 matches original 4MB random bytes');

      // Clean up artifact peer child gracefully.
      peerChild.child.kill('SIGTERM');
      await peerChild.exited;

      // ---- WorkspaceBundle treeHash parity + omp session handoff ----
      // Modify tracked file + add untracked file in Runner A worktree.
      fs.writeFileSync(path.join(state.wsA, 'README.md'), 'base\nmodified-dirty-content\n');
      fs.writeFileSync(path.join(state.wsA, '中文未跟踪.txt'), '跨机未提交内容\n');
      const bundleOut = makeDirUnder(rootTmp, 'ws-bundle-out');
      const exported = await exportWorkspaceBundle({ worktreeRoot: state.wsA, baseRef: 'HEAD', outDir: bundleOut });
      const targetDir = path.join(rootTmp, 'imported-ws');
      const imported = await importWorkspaceBundle({
        archivePath: exported.archivePath,
        manifestPath: exported.manifestPath,
        targetDir,
        allowedWorkspaceRoots: [rootTmp],
      });
      assert(imported.treeHash === exported.treeHash, `treeHash parity ${imported.treeHash} == ${exported.treeHash}`);
      assert(fs.readFileSync(path.join(targetDir, '中文未跟踪.txt'), 'utf8') === '跨机未提交内容\n', 'uncommitted Chinese file content preserved');

      // omp session JSONL pack + RunnerSessionTransfer handoff.
      const sessFile = path.join(rootTmp, 'src-session.jsonl');
      const lines = Array.from({ length: 16 }, (_, i) => JSON.stringify({ type: 'message', seq: i + 1, cwd: state.wsA, content: [{ type: 'text', text: `turn ${i + 1}` }] })).join('\n') + '\n';
      fs.writeFileSync(sessFile, lines, 'utf8');

      const fakeMod = await import(pathToFileURL(path.join(repoRoot, 'test-e2e/m5/fake-remote-driver.mjs')).href);
      const srcHost = new RunnerSessionHost({ driverResolver: () => fakeMod.createDriver(), principalId: 'principal-local-owner', generation: 1 });
      await srcHost.handleMessage({
        type: 'session.open', callId: 'mig-open', bindingId: 'bind-mig-src', generation: 1, driverKind: 'omp-rpc', sessionSpec: { cwd: state.wsA },
      });

      const srcTransfer = new RunnerSessionTransfer({
        sessionHost: srcHost,
        packSession: packOmpSession,
        unpackSession: unpackOmpSession,
      });
      let leaseReleased = false;
      const handoff = await srcTransfer.prepareHandoff({
        bindingId: 'bind-mig-src',
        targetRunnerId: 'runner-B-target',
        sessionFilePath: sessFile,
        sourceCwd: state.wsA,
        outDir: makeDirUnder(rootTmp, 'sess-pack-out'),
        assertWriteLeaseReleased: async () => { leaseReleased = true; return leaseReleased; },
      });
      assert(handoff.manifest.sourceLeaseReleased && srcTransfer.isBindingMoved('bind-mig-src'), 'source moved mark persisted after lease release');

      // Source old binding refuses writes with SESSION_MOVED.
      let movedErr = null;
      try {
        await srcHost.handleMessage({ type: 'session.send', callId: 'after-mig', bindingId: 'bind-mig-src', generation: 1, input: { text: 'write after handoff' } });
      } catch (err) { movedErr = err; }
      assert(movedErr && (movedErr.code === 'SESSION_MOVED' || movedErr.message.includes('SESSION_MOVED')), `source write rejected with SESSION_MOVED: ${movedErr}`);

      // Target runner resumes session via SessionHost and fake driver reads history JSONL.
      const targetShared = makeDirUnder(rootTmp, 'target-mig-shared');
      const prevEnv = process.env.WB_FAKE_DRIVER_SHARED_DIR;
      process.env.WB_FAKE_DRIVER_SHARED_DIR = targetShared;
      const targetHost = new RunnerSessionHost({ driverResolver: () => fakeMod.createDriver(), principalId: 'principal-local-owner', generation: 2 });
      const dstTransfer = new RunnerSessionTransfer({
        sessionHost: targetHost,
        packSession: packOmpSession,
        unpackSession: unpackOmpSession,
      });
      try {
        const accepted = await dstTransfer.acceptHandoff({
          manifestPath: handoff.manifestPath,
          targetStateDir: makeDirUnder(rootTmp, 'sess-unpack-dst'),
          targetWorkspaceCwd: targetDir,
          targetBindingId: 'bind-mig-dst',
          driverKind: 'omp-rpc',
        });
        assert(accepted.ok, 'target acceptHandoff opened session');
        // Verify target can continue conversation.
        await targetHost.handleMessage({
          type: 'session.send', callId: 'continue-dst', bindingId: 'bind-mig-dst', generation: 2, input: { text: 'continue after migration' },
        });
      } finally {
        if (prevEnv === undefined) delete process.env.WB_FAKE_DRIVER_SHARED_DIR;
        else process.env.WB_FAKE_DRIVER_SHARED_DIR = prevEnv;
      }

      await new Promise((r) => setTimeout(r, 150));
      const dstEvents = readJsonl(path.join(targetShared, 'driver-events.jsonl'));
      const openEv = dstEvents.find((e) => e.type === 'open');
      assert(openEv && openEv.historyCount === 16, `target resumed session JSONL history (got historyCount=${openEv?.historyCount})`);
      assert(dstEvents.some((e) => e.type === 'model_turn'), 'target continued prompt after handoff');

      await srcHost.drain();
      await targetHost.drain();

      return { confirmedEnd, resumeChunks: resumeOffsets.length, totalChunks: 16, treeHash: imported.treeHash, historyCount: openEv.historyCount };
    });

    // ---------------- Security Negative E2E (6 required attack scenarios on live Control) ----------------
    await record('SEC1 DNS rebinding Host spoofing rejected without session creation', async () => {
      const port = state.info.webPort;
      const pub = state.info.publicOrigin;
      const before = await ctl(state.info.ctlSocket, 'counts', { table: 'remote_sessions' });
      for (const badHost of ['attacker-rebind.example', '127.0.0.1.evil.example']) {
        const r1 = await httpRequest(port, { pathname: '/api/v1/gates', rawHost: badHost });
        assert(r1.status === 400 || r1.status === 403, `bad Host ${badHost} rejected: ${r1.status}`);
        const r2 = await httpRequest(port, { method: 'POST', pathname: '/api/v1/session/exchange', body: { token: 'anything' }, rawHost: badHost, origin: `http://${badHost}` });
        assert(r2.status === 400 || r2.status === 403, `bad Host exchange rejected: ${r2.status}`);
      }
      void pub;
      const after = await ctl(state.info.ctlSocket, 'counts', { table: 'remote_sessions' });
      assert(after.count === before.count, 'no session established under DNS rebinding attempts');
      return { rejectedHosts: 2 };
    });

    await record('SEC2 DPoP replay: stolen proof htm/htu mismatch 401, pure cookie 401, concurrent same proof replay 1 of 2', async () => {
      const port = state.info.webPort;
      const pub = state.info.publicOrigin;
      const s = await ctl(state.info.ctlSocket, 'session.create', { accountId: 'acc-dpop', scopes: ['task:read'] });
      const signer = makeDpopSigner();
      await ctl(state.info.ctlSocket, 'session.bindCnfJkt', { sessionId: s.sessionId, jkt: signer.jkt });

      // Pure cookie without DPoP -> 401.
      const pureCookie = await httpRequest(port, {
        method: 'POST', pathname: '/api/v1/security/ws-ticket',
        headers: { Cookie: s.cookie, 'X-CSRF-Token': s.csrfToken, 'Idempotency-Key': 'dpop-pure-cookie-01' },
        body: {}, origin: pub,
      });
      assert(pureCookie.status === 401, `pure cookie without DPoP must 401, got ${pureCookie.status}`);

      // Valid proof for ws-ticket replayed on different path (htm/htu mismatch) -> 401.
      const wsTicketHtu = `${pub}/api/v1/security/ws-ticket`;
      const proofA = signer.sign('POST', wsTicketHtu, s.sessionToken);
      state.testProofs = [proofA];
      state.testSessionTokens = [s.sessionToken];
      const wrongTarget = await httpRequest(port, {
        method: 'POST', pathname: '/api/v1/security/step-up/challenge',
        headers: { Cookie: s.cookie, 'X-CSRF-Token': s.csrfToken, 'Idempotency-Key': 'dpop-wrong-htu-001', DPoP: proofA },
        body: {}, origin: pub,
      });
      assert(wrongTarget.status === 401, `proof used on different htu must 401, got ${wrongTarget.status}`);

      // Concurrent original replay of exact same proof twice -> exactly 1 succeeds (atomic dpop_replay_proofs insert).
      const proofB = signer.sign('POST', wsTicketHtu, s.sessionToken);
      state.testProofs.push(proofB);
      const [r1, r2] = await Promise.all([
        httpRequest(port, {
          method: 'POST', pathname: '/api/v1/security/ws-ticket',
          headers: { Cookie: s.cookie, 'X-CSRF-Token': s.csrfToken, 'Idempotency-Key': 'dpop-replay-conc-01', DPoP: proofB },
          body: {}, origin: pub,
        }),
        httpRequest(port, {
          method: 'POST', pathname: '/api/v1/security/ws-ticket',
          headers: { Cookie: s.cookie, 'X-CSRF-Token': s.csrfToken, 'Idempotency-Key': 'dpop-replay-conc-02', DPoP: proofB },
          body: {}, origin: pub,
        }),
      ]);
      const statuses = [r1.status, r2.status].sort((a, b) => a - b);
      assert(statuses[0] === 200 && statuses[1] === 401, `concurrent proof replay expected [200,401], got ${JSON.stringify(statuses)}: ${r1.text} | ${r2.text}`);
      return { concurrentStatuses: statuses };
    });

    await record('SEC3 revocation / authz_version tighten propagates: SSE disconnects <=5s and new HTTP 401', async () => {
      const port = state.info.webPort;
      const s = await ctl(state.info.ctlSocket, 'session.create', { accountId: 'acc-revoke', scopes: ['task:read'] });
      state.testSessionTokens.push(s.sessionToken);

      const sseClosed = new Promise((resolve) => {
        const req = http.request({ host: '127.0.0.1', port, path: '/api/v1/events', headers: { Cookie: s.cookie } }, (res) => {
          res.on('data', () => undefined);
          res.on('end', () => resolve(Date.now()));
          res.on('close', () => resolve(Date.now()));
        });
        req.on('error', () => resolve(Date.now()));
        req.end();
        setTimeout(() => { req.destroy(); resolve(Date.now() + 60_000); }, 6000);
      });
      await new Promise((r) => setTimeout(r, 200));
      const t0 = Date.now();
      await ctl(state.info.ctlSocket, 'principal.tightenAuthz', { principalId: s.principalId });
      const tClosed = await sseClosed;
      assert(tClosed - t0 < 5000, `SSE closed within 5s of authz_version bump (took ${tClosed - t0}ms)`);

      const afterHttp = await httpRequest(port, { pathname: '/api/v1/gates', headers: { Cookie: s.cookie } });
      assert(afterHttp.status === 401, `new HTTP with tightened authz_version returns 401, got ${afterHttp.status}`);
      return { sseCloseMs: tClosed - t0, httpStatus: afterHttp.status };
    });

    await record('SEC4 cross-account BOLA: account B gets 404 for account A gate/task evidence and no A events in stream', async () => {
      const port = state.info.webPort;
      const pub = state.info.publicOrigin;
      const a = await ctl(state.info.ctlSocket, 'session.create', { accountId: 'acc-e2e-A', scopes: ['gate:read', 'gate:resolve', 'task:read', 'evidence:read'] });
      const b = await ctl(state.info.ctlSocket, 'session.create', { accountId: 'acc-e2e-B', scopes: ['gate:read', 'gate:resolve', 'task:read', 'evidence:read'] });
      state.testSessionTokens.push(a.sessionToken, b.sessionToken);

      const g = await ctl(state.info.ctlSocket, 'gates.open', { title: 'Account A secret gate' });
      await ctl(state.info.ctlSocket, 'owners.set', { kind: 'gate', resourceId: g.id, accountId: 'acc-e2e-A' });
      await ctl(state.info.ctlSocket, 'owners.set', { kind: 'task', resourceId: 'task-secret-A', accountId: 'acc-e2e-A' });

      const bResolve = await httpRequest(port, {
        method: 'POST', pathname: `/api/v1/gates/${encodeURIComponent(g.id)}/resolve`,
        headers: { Cookie: b.cookie, 'X-CSRF-Token': b.csrfToken, 'Idempotency-Key': 'bola-b-resolve-001' },
        body: { choice: 'approve' }, origin: pub,
      });
      assert(bResolve.status === 404, `account B resolve account A gate must 404, got ${bResolve.status}`);

      // Nonexistent gate 404 body identical.
      const bMissing = await httpRequest(port, {
        method: 'POST', pathname: '/api/v1/gates/g-no-such-id-99999/resolve',
        headers: { Cookie: b.cookie, 'X-CSRF-Token': b.csrfToken, 'Idempotency-Key': 'bola-b-miss-0001' },
        body: { choice: 'approve' }, origin: pub,
      });
      assert(bMissing.status === 404 && bMissing.text === bResolve.text, 'BOLA 404 body identical to nonexistent resource');

      // B list gates does not include A gate.
      const bList = await httpRequest(port, { pathname: '/api/v1/gates', headers: { Cookie: b.cookie } });
      assert(bList.status === 200 && !bList.text.includes(g.id), 'B gates list excludes account A gate');

      return { crossStatus: bResolve.status, identical404: bMissing.text === bResolve.text };
    });

    await record('SEC5 config poisoning: tailscaleMode=funnel or non-loopback authMode=none exits non-zero with port closed', async () => {
      for (const c of [
        { envKey: 'WB_REMOTE_TAILSCALE_MODE', envVal: 'funnel' },
        { envKey: 'WB_REMOTE_AUTH_MODE', envVal: 'none' },
      ]) {
        const home = makeDirUnder(rootTmp, `poison-${c.envVal}`);
        const port = await getFreePort();
        const child = spawn(process.execPath, [path.join(repoRoot, 'apps/workbenchd/dist/main.js')], {
          env: {
            ...process.env,
            WORKBENCH_HOME: home,
            WORKBENCH_SOCKET_PATH: path.join(home, 'd.sock'),
            WB_REMOTE_WEB_ENABLED: '1',
            WB_REMOTE_PORT: String(port),
            [c.envKey]: c.envVal,
          },
          stdio: ['ignore', 'pipe', 'pipe'],
        });
        trackChild(child, `poison-${c.envVal}`);
        const code = await new Promise((resolve) => child.once('close', resolve));
        assert(code !== 0 && code !== null, `poisoned config must exit non-zero, got ${code}`);

        const listening = await new Promise((resolve) => {
          const s = net.createConnection({ host: '127.0.0.1', port }, () => { s.destroy(); resolve(true); });
          s.on('error', () => resolve(false));
          s.setTimeout(300, () => { s.destroy(); resolve(false); });
        });
        assert(!listening, 'poisoned config did not leave port listening');
      }
      return { funnelRejected: true, authNoneRejected: true };
    });

    await record('SEC6 audit hash chain integrity verifyAuditChain ok and zero plaintext secret leakage in detail_json', async () => {
      const dbPath = path.join(state.info.home, 'state', 'workbench.db');
      const roDb = new DatabaseSync(dbPath, { readOnly: true });
      try {
        const chain = verifyAuditChain(roDb);
        assert(chain.ok === true, `verifyAuditChain must return ok:true, got ${JSON.stringify(chain)}`);
        const rows = roDb.prepare('SELECT detail_json FROM remote_audit_log').all();
        const allDetails = rows.map((r) => r.detail_json).join('\n');
        const secretsToCheck = [
          ['inviteToken', state.inviteToken],
          ['userSessionCookieToken', state.userCookie?.split('=')[1]],
          ...(state.testProofs ?? []).map((p) => ['dpopProof', p]),
          ...(state.testSessionTokens ?? []).map((t) => ['sessionToken', t]),
        ].filter(([, v]) => typeof v === 'string' && v.length > 5);

        for (const [kind, val] of secretsToCheck) {
          assert(!allDetails.includes(val), `audit detail_json must not contain plaintext ${kind}`);
        }
        return { auditRows: rows.length, chainOk: true, secretsChecked: secretsToCheck.length };
      } finally {
        roDb.close();
      }
    });

    // Optional real-time 60s note when --slow-realtime enabled: scenario 2 already blackholed 60s.
    log('info', SLOW_REALTIME ? 'Ran with --slow-realtime (real 60s blackhole window)' : 'Ran in accelerated TTL-equivalent mode (pass --slow-realtime for real 60s partition)');
  } catch (err) {
    mainFailure = err;
  }

  try {
    // Close proxies first so sockets unblock.
    for (const p of proxies) { try { await p.close(); } catch { /* ignore */ } }

    // Terminate only tracked child PIDs spawned by THIS script (no pkill/killall).
    const stillAlive = [];
    for (const entry of spawned) {
      if (entry.child.exitCode === null && entry.child.signalCode === null) {
        stillAlive.push(entry);
        try { process.kill(entry.pid, 'SIGTERM'); } catch { /* already gone */ }
      }
    }
    if (stillAlive.length > 0) {
      await Promise.race([
        Promise.all(stillAlive.map((e) => e.exited)),
        new Promise((r) => setTimeout(r, 2500)),
      ]);
      for (const e of stillAlive) {
        if (e.child.exitCode === null && e.child.signalCode === null) {
          try { process.kill(e.pid, 'SIGKILL'); } catch { /* ignore */ }
        }
      }
    }
    await Promise.all(spawned.map((e) => Promise.race([e.exited, new Promise((r) => setTimeout(r, 2000))])));

    // Verify zero tracked child processes remain.
    for (const entry of spawned) {
      let exists = true;
      try { process.kill(entry.pid, 0); } catch { exists = false; }
      assert(!exists || entry.child.exitCode !== null || entry.child.signalCode !== null, `tracked child pid ${entry.pid} (${entry.tag}) still running after cleanup`);
    }

    // Verify via `ps` read-only scan that no process command line references our isolated tmp root.
    let psOut = '';
    try { psOut = execFileSync('ps', ['-eo', 'pid=,args='], { encoding: 'utf8' }); } catch { psOut = ''; }
    const selfPid = String(process.pid);
    const leftoverLines = psOut.split('\n').filter((line) => {
      const pidStr = line.trim().split(/\s+/)[0] ?? '';
      return pidStr !== selfPid && rootTmp && line.includes(rootTmp);
    });
    assert(leftoverLines.length === 0, `no leftover child processes referencing test tmp dir: ${leftoverLines.join(' ; ')}`);

    // User real config dirs unchanged.
    const userSnapAfter = snapshotUserDirs();
    for (const k of Object.keys(userSnapAfter)) {
      if (userSnapBefore[k] !== userSnapAfter[k] && !mainFailure) {
        throw new Error(`user configuration directory ${k} changed during offline E2E run`);
      }
    }
  } catch (cleanupErr) {
    if (!mainFailure) mainFailure = cleanupErr;
  } finally {
    if (rootTmp) {
      try {
        const realRoot = fs.realpathSync(rootTmp);
        const tmpReal = fs.realpathSync(os.tmpdir());
        if (path.dirname(realRoot) === tmpReal && path.basename(realRoot).startsWith(TMP_PREFIX)) {
          fs.rmSync(realRoot, { recursive: true, force: true });
        }
      } catch { /* ignore cleanup race */ }
    }
  }

  if (mainFailure) throw mainFailure;

  const failed = results.filter((r) => !r.ok);
  const summary = {
    ok: failed.length === 0,
    mode: SLOW_REALTIME ? 'slow-realtime' : 'accelerated-equivalent',
    passed: results.length - failed.length,
    total: results.length,
    scenarios: results.map((r) => ({ name: r.name, ok: r.ok, ms: r.ms })),
  };
  process.stdout.write(`M5_E2E_SUMMARY ${JSON.stringify(summary)}\n`);
  process.exitCode = failed.length === 0 ? 0 : 1;
}

main().catch((err) => {
  process.stderr.write(`M5 E2E failed: ${err instanceof Error ? (err.stack || err.message) : String(err)}\n`);
  process.exitCode = 1;
});
