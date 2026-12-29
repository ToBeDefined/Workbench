import { afterEach, beforeAll, describe, expect, it } from 'vitest';
import { spawn, execFileSync, type ChildProcess } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import { fileURLToPath } from 'node:url';
import { WebSocketServer, WebSocket } from 'ws';
import { parseRunnerArgs } from '../src/config.js';
import { collectRunnerLabels } from '../src/labels.js';
import {
  RUNNER_ALLOWED_METHODS,
  buildSafeGitArgv,
  runRunnerGit,
  spawnSanitizedAgent,
} from '../src/dial.js';
import { startRunnerProcess, type RunnerProcessHandle } from '../src/main.js';

const here = path.dirname(fileURLToPath(import.meta.url));
const appRoot = path.resolve(here, '..');
const distMain = path.join(appRoot, 'dist', 'main.js');
const TEMP_PREFIX = 'wb-runner-boot-';

const tmpRoots: string[] = [];
const children: ChildProcess[] = [];
const handles: RunnerProcessHandle[] = [];
const servers: WebSocketServer[] = [];

function makeTmp(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), TEMP_PREFIX));
  tmpRoots.push(d);
  return d;
}

beforeAll(() => {
  // Ensure all runtime dependency dist files (exports.default targets) are fresh for plain node child processes.
  execFileSync('pnpm', ['--filter', '@wb/workbench-runner...', 'run', 'build'], { cwd: path.resolve(appRoot, '../..'), stdio: 'pipe' });
}, 120_000);

afterEach(async () => {
  for (const h of handles.splice(0)) {
    try { await h.drain(); } catch { /* ignore */ }
  }
  for (const child of children.splice(0)) {
    if (child.exitCode === null && child.signalCode === null) {
      child.kill('SIGKILL');
      await new Promise((r) => child.once('close', r));
    }
  }
  for (const wss of servers.splice(0)) {
    for (const ws of wss.clients) ws.terminate();
    await new Promise<void>((resolve) => wss.close(() => resolve()));
  }
  const tmpReal = fs.realpathSync(os.tmpdir());
  while (tmpRoots.length > 0) {
    const d = tmpRoots.pop()!;
    try {
      const real = fs.realpathSync(d);
      if (path.dirname(real) === tmpReal && path.basename(real).startsWith(TEMP_PREFIX)) {
        fs.rmSync(real, { recursive: true, force: true });
      }
    } catch { /* ignore */ }
  }
});

interface FakeControlSocket {
  ws: WebSocket;
  authenticated: boolean;
  runnerId?: string;
}

interface FakeControl {
  url: string;
  mode: 'accept' | 'reject';
  hellos: Array<Record<string, unknown>>;
  labelFrames: Array<Record<string, unknown>>;
  sessionEvents: Array<Record<string, unknown>>;
  openedAcks: Array<Record<string, unknown>>;
  commandRejects: Array<Record<string, unknown>>;
  attemptTimes: number[];
  clients: Set<FakeControlSocket>;
  sendToAuthenticated(obj: Record<string, unknown>): void;
  broadcast(obj: Record<string, unknown>): void;
}

async function startFakeControl(mode: 'accept' | 'reject' = 'accept'): Promise<FakeControl> {
  const wss = new WebSocketServer({ host: '127.0.0.1', port: 0 });
  servers.push(wss);
  await new Promise<void>((resolve) => wss.once('listening', () => resolve()));
  const addr = wss.address() as { port: number };

  const state: FakeControl = {
    url: `ws://127.0.0.1:${addr.port}/runner`,
    mode,
    hellos: [],
    labelFrames: [],
    sessionEvents: [],
    openedAcks: [],
    commandRejects: [],
    attemptTimes: [],
    clients: new Set(),
    sendToAuthenticated(obj) {
      for (const c of state.clients) {
        if (c.authenticated && c.ws.readyState === WebSocket.OPEN) c.ws.send(JSON.stringify(obj));
      }
    },
    broadcast(obj) {
      for (const c of state.clients) {
        if (c.ws.readyState === WebSocket.OPEN) c.ws.send(JSON.stringify(obj));
      }
    },
  };

  wss.on('connection', (ws) => {
    const cs: FakeControlSocket = { ws, authenticated: false };
    state.clients.add(cs);
    ws.on('close', () => state.clients.delete(cs));
    ws.on('message', (raw) => {
      let msg: Record<string, unknown>;
      try { msg = JSON.parse(String(raw)) as Record<string, unknown>; } catch { return; }
      const type = String(msg.type ?? '');
      if (type === 'runner.hello') {
        state.hellos.push(msg);
        cs.runnerId = String(msg.runnerId ?? '');
        if (state.mode === 'reject') {
          state.attemptTimes.push(Date.now());
          ws.send(JSON.stringify({ type: 'runner.challenge', challenge: { audience: `runner:${cs.runnerId}`, nonce: crypto.randomBytes(16).toString('hex'), exp: Date.now() + 30_000 } }));
        } else {
          ws.send(JSON.stringify({ type: 'runner.challenge', challenge: { audience: `runner:${cs.runnerId}`, nonce: crypto.randomBytes(16).toString('hex'), exp: Date.now() + 30_000 } }));
        }
        return;
      }
      if (type === 'runner.challenge_response') {
        if (state.mode === 'reject') {
          ws.send(JSON.stringify({ type: 'runner.error', code: 'AUTH_FAILED', message: 'signature rejected by fake control' }));
          ws.close(4003, 'auth failed');
          return;
        }
        try {
          const ch = msg.challenge as { audience: string; nonce: string; exp: number };
          const payload = Buffer.from(`wb-auth-v1\nrunner\n${ch.audience}\n${ch.nonce}\n${ch.exp}`, 'utf8');
          const pub = crypto.createPublicKey({ key: Buffer.from(String(msg.publicKeySpki), 'base64'), format: 'der', type: 'spki' });
          const ok = crypto.verify(null, payload, pub, Buffer.from(String(msg.signature), 'base64')) && ch.exp > Date.now();
          if (!ok) throw new Error('invalid signature');
          cs.authenticated = true;
          ws.send(JSON.stringify({ type: 'runner.ready', runnerId: cs.runnerId }));
        } catch {
          ws.send(JSON.stringify({ type: 'runner.error', code: 'AUTH_FAILED' }));
          ws.close(4003, 'bad signature');
        }
        return;
      }
      if (type === 'runner.labels') state.labelFrames.push(msg);
      else if (type === 'session.event') state.sessionEvents.push(msg);
      else if (type === 'session.opened') state.openedAcks.push(msg);
      else if (type === 'command_rejected') state.commandRejects.push(msg);
    });
  });

  return state;
}

function waitFor(cond: () => boolean, timeoutMs = 8000, label = 'condition'): Promise<void> {
  return new Promise((resolve, reject) => {
    const start = Date.now();
    const tick = () => {
      if (cond()) { resolve(); return; }
      if (Date.now() - start > timeoutMs) { reject(new Error(`timeout waiting for ${label}`)); return; }
      setTimeout(tick, 20);
    };
    tick();
  });
}

function spawnRunnerChild(args: string[]): ChildProcess {
  const child = spawn(process.execPath, [distMain, ...args], { stdio: ['ignore', 'pipe', 'pipe'] });
  children.push(child);
  return child;
}

function waitChildExit(child: ChildProcess, timeoutMs = 10_000): Promise<number | null> {
  return new Promise((resolve, reject) => {
    if (child.exitCode !== null) { resolve(child.exitCode); return; }
    const timer = setTimeout(() => reject(new Error('child exit timeout')), timeoutMs);
    child.once('close', (code) => { clearTimeout(timer); resolve(code); });
  });
}

describe('workbench-runner process boot, WSS handshake, fences and graceful drain', () => {
  it('spawns real runner subprocess that connects via outbound WSS, reports labels and enforces 0700/0600 perms', async () => {
    const root = makeTmp();
    const stateDir = path.join(root, 'runner-state');
    const wsRoot = path.join(root, 'workspace');
    fs.mkdirSync(wsRoot);
    const control = await startFakeControl('accept');

    const child = spawnRunnerChild([
      '--state-dir', stateDir,
      '--control-url', control.url,
      '--device-name', 'runner-boot-device',
      '--label', 'pool=mobile',
      '--allowed-root', wsRoot,
    ]);

    await waitFor(() => control.labelFrames.length >= 1, 10_000, 'labels frame after handshake');
    const lf = control.labelFrames[0];
    const labels = lf.labels as Record<string, unknown>;
    expect(labels.os).toBe(process.platform);
    expect(labels.arch).toBe(process.arch);
    expect(labels.tags).toContain('pool=mobile');
    expect(control.hellos).toHaveLength(1);

    expect(fs.statSync(stateDir).mode & 0o777).toBe(0o700);
    const keyPath = path.join(stateDir, 'keys', 'runner-boot-device.key.pem');
    expect(fs.existsSync(keyPath)).toBe(true);
    expect(fs.statSync(keyPath).mode & 0o777).toBe(0o600);

    // Runner never listens on any inbound port.
    child.kill('SIGTERM');
    expect(await waitChildExit(child)).toBe(0);
  });

  it('dedupes repeated commandId open/prompt so session is never created twice', async () => {
    const root = makeTmp();
    const stateDir = path.join(root, 'state');
    const wsRoot = path.join(root, 'ws');
    fs.mkdirSync(wsRoot);
    const control = await startFakeControl('accept');

    const { LoopbackAgentDriver } = await import('../src/main.js');
    let openCount = 0;
    const baseDriver = new LoopbackAgentDriver(100);
    const handle = await startRunnerProcess({
      config: parseRunnerArgs([
        '--state-dir', stateDir, '--control-url', control.url, '--device-name', 'dedupe-runner',
        '--allowed-root', wsRoot,
      ]),
      driverResolver: () => ({
        kind: 'omp-rpc',
        probe: (i) => baseDriver.probe(i),
        open: async (spec, ctx) => { openCount += 1; return baseDriver.open(spec, ctx); },
      }),
      exitProcess: false,
      installSignalHandlers: false,
    });
    handles.push(handle);
    await handle.ready;

    const openFrame = {
      type: 'session.open',
      callId: 'call-dup-1',
      commandId: 'dup-cmd-1',
      bindingId: 'bind-dup',
      generation: 1,
      driverKind: 'local-loopback',
      sessionSpec: { cwd: wsRoot },
    };
    control.broadcast(openFrame);
    control.broadcast(openFrame);
    control.broadcast({ type: 'command', commandId: 'dup-prompt-1', method: 'session.send', params: { bindingId: 'bind-dup', input: { text: 'hi' } } });
    control.broadcast({ type: 'command', commandId: 'dup-prompt-1', method: 'session.send', params: { bindingId: 'bind-dup', input: { text: 'hi' } } });

    await waitFor(() => openCount >= 1 && control.sessionEvents.length >= 1, 4000, 'session opened once');
    await new Promise((r) => setTimeout(r, 150));
    expect(openCount).toBe(1);
  });

  it('enters draining on SIGTERM, rejects new session.open and exits 0 after in-flight turn completes', async () => {
    const root = makeTmp();
    const stateDir = path.join(root, 'state');
    const wsRoot = path.join(root, 'ws');
    fs.mkdirSync(wsRoot);
    const control = await startFakeControl('accept');

    const child = spawnRunnerChild([
      '--state-dir', stateDir, '--control-url', control.url, '--device-name', 'drain-runner',
      '--allowed-root', wsRoot, '--drain-timeout-ms', '5000', '--fake-turn-ms', '600',
    ]);
    await waitFor(() => control.labelFrames.length >= 1, 10_000, 'runner ready');

    control.broadcast({ type: 'session.open', callId: 'c1', bindingId: 'b1', generation: Date.now(), driverKind: 'local-loopback', sessionSpec: { cwd: wsRoot } });
    await waitFor(() => control.openedAcks.some((m) => m.bindingId === 'b1' && m.ok === true), 4000, 'b1 opened');
    control.broadcast({ type: 'session.send', callId: 's1', bindingId: 'b1', generation: Date.now(), input: { text: 'finish me before exit' } });
    await waitFor(() => control.sessionEvents.some((m) => (m.event as { type: string }).type === 'turn_started'), 4000, 'turn started');

    child.kill('SIGTERM');
    await waitFor(() => control.labelFrames.length >= 1 && fs.existsSync(path.join(stateDir, 'audit.jsonl')) && fs.readFileSync(path.join(stateDir, 'audit.jsonl'), 'utf8').includes('drain_start'), 3000, 'drain started');

    // While draining, Control tries to open a new session -> must be rejected.
    control.broadcast({ type: 'session.open', callId: 'c-late', bindingId: 'b-late', generation: Date.now(), driverKind: 'local-loopback', sessionSpec: { cwd: wsRoot } });

    expect(await waitChildExit(child, 8000)).toBe(0);
    expect(control.openedAcks.some((m) => m.bindingId === 'b-late' && m.ok === false)).toBe(true);
    expect(control.sessionEvents.some((m) => (m.event as { type: string }).type === 'turn_completed')).toBe(true);
  });

  it('retries with bounded exponential backoff when handshake signature is rejected and stays alive', async () => {
    const root = makeTmp();
    const stateDir = path.join(root, 'state');
    const wsRoot = path.join(root, 'ws');
    fs.mkdirSync(wsRoot);
    const control = await startFakeControl('reject');

    const child = spawnRunnerChild([
      '--state-dir', stateDir, '--control-url', control.url, '--device-name', 'reject-runner',
      '--allowed-root', wsRoot, '--reconnect-base-delay-ms', '200',
    ]);

    await waitFor(() => control.attemptTimes.length >= 2, 5000, 'at least 2 rejected attempts');
    await new Promise((r) => setTimeout(r, 900));

    expect(child.exitCode).toBeNull(); // still alive, not crash-looping to exit
    expect(control.attemptTimes.length).toBeGreaterThanOrEqual(2);
    expect(control.attemptTimes.length).toBeLessThanOrEqual(5); // bounded attempts in observation window

    const firstGap = control.attemptTimes[1] - control.attemptTimes[0];
    expect(firstGap).toBeGreaterThanOrEqual(150);

    child.kill('SIGTERM');
    expect(await waitChildExit(child)).toBe(0);
  });

  it('rejects workbench-control aud, non-allowlisted method and escaping/symlink cwd with local audit records', async () => {
    const root = makeTmp();
    const stateDir = path.join(root, 'state');
    const allowed = path.join(root, 'allowed');
    const outside = path.join(root, 'outside');
    fs.mkdirSync(path.join(allowed, 'sub'), { recursive: true });
    fs.mkdirSync(outside, { recursive: true });
    const linkInAllowed = path.join(allowed, 'escape-link');
    fs.symlinkSync(outside, linkInAllowed);
    const control = await startFakeControl('accept');

    const handle = await startRunnerProcess({
      config: parseRunnerArgs(['--state-dir', stateDir, '--control-url', control.url, '--allowed-root', allowed]),
      exitProcess: false,
      installSignalHandlers: false,
    });
    handles.push(handle);
    await handle.ready;

    expect(RUNNER_ALLOWED_METHODS).toContain('session.open');
    expect(RUNNER_ALLOWED_METHODS).not.toContain('shell.exec');

    await handle.handleInboundMessage({
      type: 'command', commandId: 'bad-aud', method: 'session.open', aud: 'workbench-control',
      params: { cwd: path.join(allowed, 'sub'), driverKind: 'local-loopback' },
    });
    await handle.handleInboundMessage({
      type: 'command', commandId: 'bad-method', method: 'shell.exec', aud: `runner:${handle.runnerId}`,
      params: { cmd: 'whoami' },
    });
    await handle.handleInboundMessage({
      type: 'session.open', callId: 'bad-cwd-1', bindingId: 'bad-b1', generation: Date.now(),
      sessionSpec: { cwd: outside },
    });
    await handle.handleInboundMessage({
      type: 'session.open', callId: 'bad-cwd-link', bindingId: 'bad-b2', generation: Date.now(),
      sessionSpec: { cwd: linkInAllowed },
    });
    await new Promise((r) => setTimeout(r, 50));

    const auditText = fs.readFileSync(path.join(stateDir, 'audit.jsonl'), 'utf8');
    expect(auditText).toContain('reject_audience');
    expect(auditText).toContain('reject_method');
    expect(auditText).toContain('reject_cwd');
    // None of the rejected sessions were created on the local host.
    expect(control.openedAcks.some((m) => m.ok === true)).toBe(false);
    expect(handle.isDraining()).toBe(false);
  });

  it('strips SSH_AUTH_SOCK from spawned agent env and disables git hooks / unsafe protocols', async () => {
    const root = makeTmp();
    const allowed = path.join(root, 'repo');
    const outside = path.join(root, 'outside');
    fs.mkdirSync(allowed);
    fs.mkdirSync(outside);

    const prevSock = process.env.SSH_AUTH_SOCK;
    const prevPid = process.env.SSH_AGENT_PID;
    process.env.SSH_AUTH_SOCK = '/tmp/fake-ssh-agent.sock';
    process.env.SSH_AGENT_PID = '424242';
    try {
      const child = spawnSanitizedAgent({
        program: process.execPath,
        args: ['-e', 'process.stdout.write(JSON.stringify({sock: process.env.SSH_AUTH_SOCK ?? null, agentPid: process.env.SSH_AGENT_PID ?? null}))'],
        cwd: allowed,
        allowedProjectRoots: [allowed],
      });
      let out = '';
      child.stdout!.on('data', (c: Buffer) => { out += c.toString('utf8'); });
      const code = await new Promise<number | null>((r) => child.on('close', r));
      expect(code).toBe(0);
      const parsed = JSON.parse(out) as { sock: string | null; agentPid: string | null };
      expect(parsed.sock).toBeNull();
      expect(parsed.agentPid).toBeNull();
    } finally {
      if (prevSock === undefined) delete process.env.SSH_AUTH_SOCK; else process.env.SSH_AUTH_SOCK = prevSock;
      if (prevPid === undefined) delete process.env.SSH_AGENT_PID; else process.env.SSH_AGENT_PID = prevPid;
    }

    const gitEnv = { GIT_CONFIG_NOSYSTEM: '1', GIT_CONFIG_GLOBAL: '/dev/null' };
    execFileSync('git', ['init', '-q'], { cwd: allowed, env: { ...process.env, ...gitEnv } });
    execFileSync('git', ['-c', 'user.email=t@t', '-c', 'user.name=t', 'commit', '-q', '--allow-empty', '-m', 'init'], { cwd: allowed, env: { ...process.env, ...gitEnv } });
    execFileSync('git', ['branch', 'evil'], { cwd: allowed, env: { ...process.env, ...gitEnv } });

    const marker = path.join(root, 'HOOK_EXECUTED_MARKER');
    const hookPath = path.join(allowed, '.git', 'hooks', 'post-checkout');
    fs.mkdirSync(path.dirname(hookPath), { recursive: true });
    fs.writeFileSync(hookPath, `#!/bin/sh\ntouch "${marker}"\n`, { mode: 0o755 });
    fs.chmodSync(hookPath, 0o755);

    const safeArgv = buildSafeGitArgv(['checkout', 'evil']);
    expect(safeArgv).toContain('core.hooksPath=/dev/null');
    expect(safeArgv).toContain('protocol.ext.allow=never');
    expect(safeArgv).toContain('protocol.file.allow=user');

    const res = await runRunnerGit(['checkout', 'evil'], { cwd: allowed, allowedProjectRoots: [allowed] });
    expect(res.exitCode).toBe(0);
    expect(fs.existsSync(marker)).toBe(false);

    await expect(runRunnerGit(['status'], { cwd: outside, allowedProjectRoots: [allowed] })).rejects.toThrow(/outside Runner allowedProjectRoots/);
  });

  it('collectRunnerLabels degrades cleanly when probes fail and parses label overrides', async () => {
    const labels = await collectRunnerLabels({
      probe: async () => false,
      overrides: ['simctl=false', 'tagKey=value'],
      maxConcurrentJobs: 3,
    });
    expect(labels.os).toBe(process.platform);
    expect(labels.arch).toBe(process.arch);
    expect(labels.capabilities.simctl).toBe(false);
    expect(labels.maxConcurrentJobs).toBe(3);
    expect(labels.gitVersion).toBeDefined();
  });
});
