import fs from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { spawn, spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));
export const REPO_ROOT = path.resolve(HERE, '..', '..');
export const FIXTURE_DIR = path.join(REPO_ROOT, 'test-e2e', 'fixtures', 'm0-ts-app');
export const FAKE_OMP_PATH = path.join(HERE, 'fake-omp-rpc.mjs');
export const WORKBENCHD_MAIN_TS = path.join(REPO_ROOT, 'apps', 'workbenchd', 'src', 'main.ts');
export const WB_BIN_TS = path.join(REPO_ROOT, 'apps', 'wb', 'src', 'bin.ts');

export function sleep(ms) {
  return new Promise((r) => setTimeout(r, ms));
}

export function isPidAlive(pid) {
  if (!Number.isInteger(pid) || pid <= 0) return false;
  try {
    process.kill(pid, 0);
    return true;
  } catch (err) {
    return err && err.code === 'EPERM';
  }
}

export function tsxLoaderPath() {
  return fileURLToPath(import.meta.resolve('tsx'));
}

export async function waitUntil(pred, timeoutMs = 10_000, label = 'condition') {
  const t0 = Date.now();
  for (;;) {
    const ok = await pred();
    if (ok) return;
    if (Date.now() - t0 > timeoutMs) throw new Error(`waitUntil timeout (${timeoutMs}ms): ${label}`);
    await sleep(40);
  }
}

export function makeScenarioEnv(home, extra = {}) {
  const gitHome = path.join(home, 'git-home');
  for (const dir of [home, gitHome, path.join(home, 'xdg-config'), path.join(home, 'xdg-data'), path.join(home, 'xdg-cache')]) {
    fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
  }
  // Deliberately build env from scratch (never spread process.env) so no real API keys/tokens leak into daemons.
  return {
    PATH: process.env.PATH || '/usr/bin:/bin:/usr/local/bin:/opt/homebrew/bin',
    LANG: 'C.UTF-8',
    LC_ALL: 'C.UTF-8',
    TMPDIR: process.env.TMPDIR || '/tmp',
    HOME: gitHome,
    WORKBENCH_HOME: home,
    XDG_CONFIG_HOME: path.join(home, 'xdg-config'),
    XDG_DATA_HOME: path.join(home, 'xdg-data'),
    XDG_CACHE_HOME: path.join(home, 'xdg-cache'),
    GIT_CONFIG_NOSYSTEM: '1',
    GIT_TERMINAL_PROMPT: '0',
    GIT_PAGER: 'cat',
    GIT_AUTHOR_NAME: 'WB E2E',
    GIT_AUTHOR_EMAIL: 'e2e@workbench.local',
    GIT_COMMITTER_NAME: 'WB E2E',
    GIT_COMMITTER_EMAIL: 'e2e@workbench.local',
    ...extra,
  };
}

function gitExec(cwd, args, extraEnv = {}, allowNonZero = false) {
  const r = spawnSync('git', ['-c', 'core.quotepath=false', '-c', 'core.hooksPath=/dev/null', ...args], {
    cwd,
    encoding: 'utf8',
    timeout: 30_000,
    env: {
      PATH: process.env.PATH || '/usr/bin:/bin',
      HOME: cwd,
      GIT_CONFIG_NOSYSTEM: '1',
      GIT_TERMINAL_PROMPT: '0',
      GIT_PAGER: 'cat',
      GIT_AUTHOR_NAME: 'WB E2E',
      GIT_AUTHOR_EMAIL: 'e2e@workbench.local',
      GIT_COMMITTER_NAME: 'WB E2E',
      GIT_COMMITTER_EMAIL: 'e2e@workbench.local',
      ...extraEnv,
    },
  });
  if (!allowNonZero && r.status !== 0) {
    throw new Error(`git ${args.join(' ')} failed (${r.status}): ${r.stderr || r.stdout}`);
  }
  return r;
}

export function runNodeTests(cwd) {
  const r = spawnSync(process.execPath, ['--test'], {
    cwd,
    encoding: 'utf8',
    timeout: 30_000,
    env: {
      PATH: process.env.PATH || '/usr/bin:/bin',
      HOME: cwd,
      TMPDIR: process.env.TMPDIR || '/tmp',
    },
  });
  return { code: r.status, signal: r.signal, stdout: r.stdout || '', stderr: r.stderr || '' };
}

export function setupFixtureRepo(baseDir) {
  const repoDir = path.join(baseDir, 'target-repo');
  fs.mkdirSync(path.dirname(repoDir), { recursive: true });
  fs.cpSync(FIXTURE_DIR, repoDir, { recursive: true });
  gitExec(repoDir, ['init', '-q']);
  gitExec(repoDir, ['add', '.']);
  gitExec(repoDir, ['-c', 'user.name=WB E2E', '-c', 'user.email=e2e@workbench.local', 'commit', '-qm', 'initial fixture with failing add test']);
  const baseSha = gitExec(repoDir, ['rev-parse', 'HEAD']).stdout.trim();
  const branch = gitExec(repoDir, ['rev-parse', '--abbrev-ref', 'HEAD']).stdout.trim();
  const initialCalcContent = fs.readFileSync(path.join(repoDir, 'src', 'calc.js'), 'utf8');
  const initialTest = runNodeTests(repoDir);
  return { repoDir, baseSha, branch, initialCalcContent, initialTest };
}

export function assertMainCheckoutUntouched(repoInfo, baseSha, branch, initialCalcContent) {
  const headNow = gitExec(repoInfo.repoDir, ['rev-parse', 'HEAD']).stdout.trim();
  const branchNow = gitExec(repoInfo.repoDir, ['rev-parse', '--abbrev-ref', 'HEAD']).stdout.trim();
  const porcelain = gitExec(repoInfo.repoDir, ['status', '--porcelain']).stdout;
  const calcNow = fs.readFileSync(path.join(repoInfo.repoDir, 'src', 'calc.js'), 'utf8');
  if (headNow !== baseSha) throw new Error(`main checkout HEAD changed: expected ${baseSha}, got ${headNow}`);
  if (branchNow !== branch) throw new Error(`main checkout branch changed: expected ${branch}, got ${branchNow}`);
  if (porcelain.trim() !== '') throw new Error(`main checkout working tree dirty after task: ${JSON.stringify(porcelain)}`);
  if (calcNow !== initialCalcContent) throw new Error('main checkout src/calc.js was modified by isolated worktree task');
  if (fs.existsSync(path.join(repoInfo.repoDir, 'src', 'mul.js'))) {
    throw new Error('src/mul.js leaked into main checkout (worktree isolation violated)');
  }
}

/** Independent tree OID computation using an isolated temporary GIT_INDEX_FILE (pure node:child_process git). */
export function computeTreeHashIndependent(worktreePath, scratchParent) {
  const tmpIdxDir = fs.mkdtempSync(path.join(scratchParent, 'wb-tree-idx-'));
  const tmpIdx = path.join(tmpIdxDir, 'index');
  try {
    const env = { GIT_INDEX_FILE: tmpIdx };
    const readHead = gitExec(worktreePath, ['read-tree', 'HEAD'], env, true);
    if (readHead.status !== 0) gitExec(worktreePath, ['read-tree', '--empty'], env);
    gitExec(worktreePath, ['add', '-A', '--', '.'], env);
    const out = gitExec(worktreePath, ['write-tree'], env).stdout.trim();
    if (!/^[0-9a-f]{40}$/.test(out)) throw new Error(`unexpected tree OID from git write-tree: ${out}`);
    return out;
  } finally {
    fs.rmSync(tmpIdxDir, { recursive: true, force: true });
  }
}

export class MiniUdsClient {
  constructor(socketPath) {
    this.socketPath = socketPath;
    this.socket = null;
    this.buf = '';
    this.nextId = 1;
    this.pending = new Map();
    this.subHandlers = new Map();
    this.earlySubEvents = new Map();
    this.closed = false;
  }

  async connect(timeoutMs = 3_000) {
    await new Promise((resolve, reject) => {
      const s = net.createConnection({ path: this.socketPath });
      this.socket = s;
      let done = false;
      const timer = setTimeout(() => {
        if (done) return;
        done = true;
        s.destroy();
        reject(new Error(`UDS connect timeout ${this.socketPath}`));
      }, timeoutMs);
      timer.unref?.();
      s.once('connect', () => {
        if (done) return;
        done = true;
        clearTimeout(timer);
        s.setNoDelay(true);
        resolve();
      });
      s.once('error', (err) => {
        if (done) return;
        done = true;
        clearTimeout(timer);
        reject(err);
      });
    });

    this.socket.on('data', (chunk) => this.onData(chunk));
    this.socket.on('error', (err) => this.onClose(err));
    this.socket.on('close', () => this.onClose(new Error('UDS socket closed')));
  }

  onData(chunk) {
    this.buf += chunk.toString('utf8');
    if (this.buf.length > 32 * 1024 * 1024) {
      this.socket?.destroy();
      return;
    }
    let idx;
    while ((idx = this.buf.indexOf('\n')) >= 0) {
      const line = this.buf.slice(0, idx);
      this.buf = this.buf.slice(idx + 1);
      if (!line.trim()) continue;
      let msg;
      try { msg = JSON.parse(line); } catch { continue; }
      if (msg.method === 'subscription.event') {
        const subId = msg.params?.subscriptionId;
        const ev = msg.params?.event;
        const cb = subId ? this.subHandlers.get(subId) : undefined;
        if (cb) cb(ev);
        else if (subId) {
          const arr = this.earlySubEvents.get(subId) || [];
          if (arr.length < 5000) arr.push(ev);
          this.earlySubEvents.set(subId, arr);
        }
        continue;
      }
      if (msg.id !== undefined && msg.id !== null) {
        const p = this.pending.get(msg.id);
        if (!p) continue;
        this.pending.delete(msg.id);
        clearTimeout(p.timer);
        if (msg.error) {
          const err = new Error(msg.error.message || 'RPC error');
          err.rpcCode = msg.error.code;
          err.domainCode = msg.error.data?.domainCode;
          err.data = msg.error.data;
          p.reject(err);
        } else {
          p.resolve(msg.result);
        }
      }
    }
  }

  onClose(err) {
    if (this.closed) return;
    this.closed = true;
    for (const [, p] of this.pending) {
      clearTimeout(p.timer);
      p.reject(err);
    }
    this.pending.clear();
  }

  request(method, params = {}, opts = {}) {
    if (!this.socket || this.closed) return Promise.reject(new Error('MiniUdsClient not connected'));
    const id = `m_${this.nextId++}`;
    const timeoutMs = opts.timeoutMs ?? 10_000;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new Error(`mini rpc timeout: ${method} after ${timeoutMs}ms`));
      }, timeoutMs);
      timer.unref?.();
      this.pending.set(id, { resolve, reject, timer });
      this.socket.write(JSON.stringify({ jsonrpc: '2.0', id, method, params }) + '\n');
    });
  }

  async subscribe(method, params, onEvent) {
    const ack = await this.request(method, params);
    const subscriptionId = ack?.subscriptionId;
    if (!subscriptionId) throw new Error(`subscribe ${method} did not return subscriptionId`);
    this.subHandlers.set(subscriptionId, onEvent);
    const early = this.earlySubEvents.get(subscriptionId);
    if (early) {
      this.earlySubEvents.delete(subscriptionId);
      for (const ev of early) onEvent(ev);
    }
    return { subscriptionId, unsubscribe: async () => { this.subHandlers.delete(subscriptionId); } };
  }

  close() {
    try { this.socket?.destroy(); } catch {}
    this.onClose(new Error('client closed'));
  }
}

/** Registry of child handles and external daemon PIDs owned by this run so cleanup never leaks processes. */
export function createProcessRegistry() {
  const children = new Set();
  const extraPids = new Set();
  const fakeOmpPids = new Set();

  return {
    trackChild(ch) {
      children.add(ch);
      return ch;
    },
    trackDaemonPid(pid) {
      if (Number.isInteger(pid) && pid > 0) extraPids.add(pid);
    },
    trackFakeOmpPidsFromLog(logPath) {
      try {
        if (!fs.existsSync(logPath)) return;
        for (const line of fs.readFileSync(logPath, 'utf8').split('\n')) {
          if (!line.trim()) continue;
          try {
            const j = JSON.parse(line);
            if (Number.isInteger(j.pid) && j.pid > 0) fakeOmpPids.add(j.pid);
          } catch {}
        }
      } catch {}
    },
    async stopPidGracefully(pid, graceMs = 4_000) {
      if (!isPidAlive(pid)) return true;
      try { process.kill(pid, 'SIGTERM'); } catch {}
      const t0 = Date.now();
      while (isPidAlive(pid) && Date.now() - t0 < graceMs) {
        await sleep(40);
      }
      if (isPidAlive(pid)) {
        try { process.kill(pid, 'SIGKILL'); } catch {}
        const t1 = Date.now();
        while (isPidAlive(pid) && Date.now() - t1 < 2_000) {
          await sleep(30);
        }
      }
      return !isPidAlive(pid);
    },
    async cleanupAll() {
      // 1) Close/kill tracked children first
      for (const ch of [...children]) {
        if (ch.exitCode === null && ch.signalCode === null && ch.pid) {
          try { ch.kill('SIGTERM'); } catch {}
        }
      }
      const deadline = Date.now() + 3_500;
      for (const ch of [...children]) {
        while (ch.exitCode === null && ch.signalCode === null && isPidAlive(ch.pid) && Date.now() < deadline) {
          await sleep(40);
        }
        if (ch.exitCode === null && ch.signalCode === null && ch.pid) {
          try { ch.kill('SIGKILL'); } catch {}
        }
      }
      // 2) Explicit tracked daemon pids
      for (const pid of [...extraPids]) {
        await this.stopPidGracefully(pid, 2_000);
      }
      // 3) Any leftover fake omp pids we recorded, ONLY after verifying cmdline matches our fake script path
      for (const pid of [...fakeOmpPids]) {
        if (!isPidAlive(pid)) continue;
        try {
          const r = spawnSync('ps', ['-o', 'command=', '-p', String(pid)], { encoding: 'utf8', timeout: 2_000 });
          const cmd = (r.stdout || '').trim();
          if (cmd.includes(FAKE_OMP_PATH)) {
            try { process.kill(pid, 'SIGKILL'); } catch {}
          }
        } catch {}
      }
      children.clear();
      extraPids.clear();
      fakeOmpPids.clear();
    },
  };
}

export async function spawnDaemon(opts) {
  const { home, socketPath, env, logFile, registry, readyTimeoutMs = 20_000, waitReady = true } = opts;
  if (!env || typeof env !== 'object') throw new Error('spawnDaemon requires an explicit env object');
  const extraArgs = opts.extraArgs ? [...opts.extraArgs] : [];
  const extraOmpBinary = opts.ompBinaryPath || env.WB_OMP_BINARY;
  if (extraOmpBinary && !extraArgs.includes('--omp')) extraArgs.push('--omp', extraOmpBinary);
  fs.mkdirSync(home, { recursive: true, mode: 0o700 });
  fs.mkdirSync(path.dirname(socketPath), { recursive: true, mode: 0o700 });
  fs.mkdirSync(path.dirname(logFile), { recursive: true, mode: 0o700 });
  const fd = fs.openSync(logFile, 'a', 0o600);
  const mergedEnv = { ...env, WORKBENCH_HOME: home, WORKBENCH_SOCKET_PATH: socketPath };
  let ch;
  try {
    ch = spawn(
      process.execPath,
      ['--conditions=source', '--import', tsxLoaderPath(), WORKBENCHD_MAIN_TS, '--home', home, '--socket', socketPath, ...extraArgs],
      {
        env: mergedEnv,
        stdio: ['ignore', fd, fd],
        detached: true,
      },
    );
  } finally {
    try { fs.closeSync(fd); } catch {}
  }
  registry.trackChild(ch);
  if (ch.pid) registry.trackDaemonPid(ch.pid);
  let spawnErr = null;
  ch.once('error', (e) => { spawnErr = e; });
  ch.unref();

  if (!waitReady) return { child: ch, pid: ch.pid, logFile, socketPath };

  const t0 = Date.now();
  let lastErr = null;
  while (Date.now() - t0 < readyTimeoutMs) {
    if (spawnErr) throw new Error(`workbenchd spawn error: ${spawnErr.message}`);
    if ((ch.exitCode !== null && ch.exitCode !== 0) || ch.signalCode) {
      const tail = fs.existsSync(logFile) ? fs.readFileSync(logFile, 'utf8').slice(-2_000) : '';
      throw new Error(`workbenchd exited before ready (code=${ch.exitCode}, signal=${ch.signalCode}); log tail:\n${tail}`);
    }
    const c = new MiniUdsClient(socketPath);
    try {
      await c.connect(500);
      const health = await c.request('system.health', {}, { timeoutMs: 2_000 });
      registry.trackDaemonPid(Number(health.pid));
      return { child: ch, client: c, health, pid: Number(health.pid), logFile, socketPath };
    } catch (err) {
      lastErr = err;
      c.close();
      await sleep(60);
    }
  }
  const tail = fs.existsSync(logFile) ? fs.readFileSync(logFile, 'utf8').slice(-2_000) : '';
  throw new Error(`workbenchd not ready within ${readyTimeoutMs}ms (${String(lastErr)}); log tail:\n${tail}`);
}

export function runWbCli({ home, args, env, timeoutMs = 60_000 }) {
  return new Promise((resolve, reject) => {
    const hasHomeFlag = args.includes('--home');
    const fullArgs = hasHomeFlag ? args : [...args, '--home', home];
    const ch = spawn(process.execPath, ['--import', tsxLoaderPath(), WB_BIN_TS, ...fullArgs], {
      env: { ...env, WORKBENCH_HOME: home },
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    let stdout = '';
    let stderr = '';
    ch.stdout.on('data', (d) => { stdout += String(d); });
    ch.stderr.on('data', (d) => { stderr += String(d); });
    const timer = setTimeout(() => {
      try { ch.kill('SIGKILL'); } catch {}
      reject(new Error(`wb ${fullArgs.join(' ')} timed out after ${timeoutMs}ms; stderr:\n${stderr}`));
    }, timeoutMs);
    ch.once('error', (err) => {
      clearTimeout(timer);
      reject(err);
    });
    ch.once('exit', (code, signal) => {
      clearTimeout(timer);
      resolve({ code, signal, stdout, stderr, args: fullArgs });
    });
  });
}

export function parseJsonLines(text) {
  return text
    .split('\n')
    .map((l) => l.trim())
    .filter(Boolean)
    .map((l) => JSON.parse(l));
}

export async function connectRpcWithRetry(socketPath, timeoutMs = 10_000) {
  const t0 = Date.now();
  let lastErr;
  while (Date.now() - t0 < timeoutMs) {
    const c = new MiniUdsClient(socketPath);
    try {
      await c.connect(500);
      await c.request('system.health', {}, { timeoutMs: 1_500 });
      return c;
    } catch (err) {
      lastErr = err;
      c.close();
      await sleep(50);
    }
  }
  throw new Error(`could not connect RPC at ${socketPath}: ${String(lastErr)}`);
}

export async function pollTaskStatus(rpc, taskId, predicate, timeoutMs = 30_000, label = 'task status') {
  let last = null;
  const t0 = Date.now();
  while (Date.now() - t0 < timeoutMs) {
    last = await rpc.request('task.get', { taskId }, { timeoutMs: 5_000 });
    if (predicate(last)) return last;
    await sleep(120);
  }
  throw new Error(`pollTaskStatus timeout (${label}) for ${taskId}: last=${JSON.stringify(last)?.slice(0, 600)}`);
}

export function readSideEffectEntries(logPath) {
  if (!fs.existsSync(logPath)) return [];
  const out = [];
  for (const line of fs.readFileSync(logPath, 'utf8').split('\n')) {
    if (!line.trim()) continue;
    try { out.push(JSON.parse(line)); } catch {}
  }
  return out;
}

export function snapshotPathMetadata(p) {
  try {
    const st = fs.statSync(p);
    if (!st.isDirectory()) return 'file';
    return JSON.stringify({
      mtimeMs: st.mtimeMs,
      entries: fs.readdirSync(p).sort().map((n) => {
        const s = fs.lstatSync(path.join(p, n));
        return `${n}:${s.mtimeMs}:${s.size}`;
      }),
    });
  } catch {
    return 'missing';
  }
}

export { os };
