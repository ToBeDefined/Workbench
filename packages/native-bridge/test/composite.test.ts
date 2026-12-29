import { describe, it, expect, beforeAll, afterEach } from 'vitest';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {
  NativeBridge,
  createNativeBridge,
  NativeAccelerationRequiredError,
} from '../src/composite.js';
import { analyzeShellCommand } from '../src/command-analyzer-ts.js';
import { digestText as tsDigestText } from '../src/log-digester-ts.js';
import { computeTreeHash as tsComputeTreeHash } from '../src/tree-hasher-ts.js';

let workerBin = '';
const bridges: NativeBridge[] = [];
const tmpDirs: string[] = [];

function track(b: NativeBridge): NativeBridge {
  bridges.push(b);
  return b;
}

function makeTmpDir(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-composite-test-'));
  const real = fs.realpathSync(d);
  expect(real.startsWith(fs.realpathSync(os.tmpdir()) + path.sep)).toBe(true);
  tmpDirs.push(real);
  return real;
}

async function makeRepoWithLog(): Promise<{ repo: string; logFile: string }> {
  const dir = makeTmpDir();
  const repo = path.join(dir, 'repo');
  fs.mkdirSync(repo);
  const g = (args: string[]) => {
    const r = spawnSync('git', args, { cwd: repo, encoding: 'utf8', env: { ...process.env, GIT_TERMINAL_PROMPT: '0' } });
    if (r.status !== 0) throw new Error(r.stderr);
  };
  g(['init', '-b', 'main']);
  g(['config', 'user.email', 't@t.local']);
  g(['config', 'user.name', 'T']);
  fs.writeFileSync(path.join(repo, 'main.ts'), 'export const x = 1;\n');
  g(['add', 'main.ts']);
  g(['commit', '-m', 'init']);
  fs.writeFileSync(path.join(repo, 'main.ts'), 'export const x = 2;\n');
  fs.writeFileSync(path.join(repo, 'extra.ts'), 'export const y = 3;\n');

  const logFile = path.join(dir, 'build.log');
  fs.writeFileSync(logFile, 'Sources/Foo.swift:10:2: error TS1234: type mismatch\nFAIL AppTests.testA: assertion failed\nbuild finished\n', 'utf8');
  return { repo, logFile };
}

beforeAll(() => {
  const res = spawnSync(process.execPath, ['scripts/build-native.mjs', '--debug'], {
    encoding: 'utf8',
    env: { ...process.env, PATH: `${path.join(os.homedir(), '.cargo', 'bin')}${path.delimiter}${process.env.PATH ?? ''}` },
  });
  if (res.status !== 0) throw new Error(`build-native failed: ${res.stderr}`);
  workerBin = JSON.parse(res.stdout.trim().split('\n').filter(Boolean).pop()!).binaryPath as string;
  expect(fs.existsSync(workerBin)).toBe(true);
}, 120_000);

afterEach(async () => {
  while (bridges.length > 0) {
    try { await bridges.pop()!.close(); } catch { /* ignore */ }
  }
  while (tmpDirs.length > 0) {
    const d = tmpDirs.pop()!;
    if (!fs.existsSync(d)) continue;
    const real = fs.realpathSync(d);
    expect(real.startsWith(fs.realpathSync(os.tmpdir()) + path.sep)).toBe(true);
    expect(path.basename(real).startsWith('wb-composite-test-')).toBe(true);
    fs.rmSync(real, { recursive: true, force: true });
  }
});

describe('NativeBridge composite auto / required / off engine selection', () => {
  it('required mode: all three interfaces execute via real Rust sidecar binary returning _engine="rust"', async () => {
    const { repo, logFile } = await makeRepoWithLog();

    // Explicit instance env AND ambient env (when run with WB_NATIVE_ACCELERATION=required verify command).
    const bridge = track(createNativeBridge({ sidecarPath: workerBin, env: { WB_NATIVE_ACCELERATION: 'required' } }));
    const prevAmbient = process.env.WB_NATIVE_ACCELERATION;
    process.env.WB_NATIVE_ACCELERATION = 'required';
    try {
      const cmdR = await bridge.analyzeCommand("ls -la 'my dir' && git status");
      expect(cmdR._engine).toBe('rust');
      expect(cmdR.parseOk).toBe(true);
      expect(cmdR.invocations[0].program).toBe('ls');
      expect(cmdR.invocations[0].argv).toContain('my dir');
      expect(typeof cmdR.durationMs).toBe('number');

      const logTextR = await bridge.digestText('Sources/Foo.swift:10:2: error: cannot find type\n');
      expect(logTextR._engine).toBe('rust');
      expect(logTextR.signatureHash).toBe(tsDigestText('Sources/Foo.swift:10:2: error: cannot find type\n').signatureHash);

      const logFileR = await bridge.digestFile(logFile);
      expect(logFileR._engine).toBe('rust');
      expect(logFileR.errorCount).toBe(1);

      const treeR = await bridge.computeTreeHash(repo);
      expect(treeR._engine).toBe('rust');
      const tsTree = await tsComputeTreeHash(repo);
      expect(treeR.treeOid).toBe(tsTree.treeOid);
      expect(treeR.fileCount).toBe(tsTree.fileCount);
    } finally {
      if (prevAmbient === undefined) delete process.env.WB_NATIVE_ACCELERATION;
      else process.env.WB_NATIVE_ACCELERATION = prevAmbient;
    }

    // Ambient env mode resolution when no instance override supplied.
    const prev = process.env.WB_NATIVE_ACCELERATION;
    process.env.WB_NATIVE_ACCELERATION = 'required';
    try {
      const ambientBridge = track(createNativeBridge({ sidecarPath: workerBin }));
      const r = await ambientBridge.analyzeCmd('echo ambient');
      expect(r._engine).toBe('rust');
    } finally {
      if (prev === undefined) delete process.env.WB_NATIVE_ACCELERATION;
      else process.env.WB_NATIVE_ACCELERATION = prev;
    }

    const st = bridge.getStats();
    expect(st.rust).toBe(4);
    expect(st.tsFallback).toBe(0);
    expect(st.byMethod['cmd.analyze'].rust).toBe(1);
  });

  it('off mode: pure TS execution labelled _engine="ts-fallback" with zero sidecar processes spawned', async () => {
    const { repo, logFile } = await makeRepoWithLog();
    const bridge = track(createNativeBridge({ sidecarPath: workerBin, env: { WB_NATIVE_ACCELERATION: 'off' } }));

    const prev = process.env.WB_NATIVE_ACCELERATION;
    // Even if ambient env is required, explicit instance off must win.
    process.env.WB_NATIVE_ACCELERATION = 'required';
    try {
      const c = await bridge.analyzeCommand('rm -rf /tmp/x');
      expect(c._engine).toBe('ts-fallback');
      expect(c.riskSignals).toEqual(analyzeShellCommand('rm -rf /tmp/x').riskSignals);

      const l = await bridge.digestText('app.swift:1:1: error: x\n');
      expect(l._engine).toBe('ts-fallback');
      expect(l.signatureHash).toBe(tsDigestText('app.swift:1:1: error: x\n').signatureHash);

      const lf = await bridge.digestFile(logFile);
      expect(lf._engine).toBe('ts-fallback');

      const t = await bridge.computeTreeHash(repo);
      expect(t._engine).toBe('ts-fallback');
      expect(t.treeOid).toBe((await tsComputeTreeHash(repo)).treeOid);
    } finally {
      if (prev === undefined) delete process.env.WB_NATIVE_ACCELERATION;
      else process.env.WB_NATIVE_ACCELERATION = prev;
    }

    expect(bridge.getClient().spawnCount).toBe(0);
    expect(bridge.getCurrentPid()).toBeNull();
    expect(bridge.getStats().rust).toBe(0);
    expect(bridge.getStats().tsFallback).toBe(4);
  });

  it('required mode with missing sidecar binary throws explicit error without spawning or faking success', async () => {
    const { repo, logFile } = await makeRepoWithLog();
    const missingBin = path.join(makeTmpDir(), 'definitely-missing-wb-native-worker');
    const bridge = track(createNativeBridge({ sidecarPath: missingBin, env: { WB_NATIVE_ACCELERATION: 'required' } }));

    await expect(bridge.analyzeCommand('ls')).rejects.toBeInstanceOf(NativeAccelerationRequiredError);
    await expect(bridge.analyzeCommand('ls')).rejects.toThrow(/WB_NATIVE_ACCELERATION=required/);
    await expect(bridge.digestFile(logFile)).rejects.toBeInstanceOf(NativeAccelerationRequiredError);
    await expect(bridge.computeTreeHash(repo)).rejects.toBeInstanceOf(NativeAccelerationRequiredError);
    expect(bridge.getClient().spawnCount).toBe(0);
    expect(bridge.getStats().tsFallback).toBe(0);
  });

  it('required mode also refuses silent TS fallback when Rust handler itself fails (e.g. missing log file)', async () => {
    const dir = makeTmpDir();
    const bridge = track(createNativeBridge({ sidecarPath: workerBin, env: { WB_NATIVE_ACCELERATION: 'required' } }));
    const missingLog = path.join(dir, 'missing-never-created.log');
    await expect(bridge.digestFile(missingLog)).rejects.toBeInstanceOf(NativeAccelerationRequiredError);
    expect(bridge.getStats().tsFallback).toBe(0);
    expect(bridge.getStats().rust).toBe(0);
  });

  it('auto mode runs Rust normally, then after killing sidecar falls back to TS automatically with equivalent results and no respawn thrash', async () => {
    const { repo, logFile } = await makeRepoWithLog();
    const bridge = track(createNativeBridge({
      sidecarPath: workerBin,
      env: { WB_NATIVE_ACCELERATION: 'auto' },
      requestTimeoutMs: 800,
      fallbackCooldownMs: 15_000,
    }));

    const rustCmd = await bridge.analyzeCommand('git status --short');
    expect(rustCmd._engine).toBe('rust');
    const rustTree = await bridge.computeTreeHash(repo);
    expect(rustTree._engine).toBe('rust');

    const pid = bridge.getCurrentPid();
    expect(pid).not.toBeNull();
    expect(() => process.kill(pid!, 0)).not.toThrow();

    // Hard kill sidecar process.
    process.kill(pid!, 'SIGKILL');
    await new Promise((r) => setTimeout(r, 60));

    const tsFallbackCmd = await bridge.analyzeCommand('git status --short');
    expect(tsFallbackCmd._engine).toBe('ts-fallback');
    expect(tsFallbackCmd.fallbackReason).toBeTruthy();
    const expectedCmd = analyzeShellCommand('git status --short');
    expect(tsFallbackCmd.parseOk).toBe(expectedCmd.parseOk);
    expect(tsFallbackCmd.invocations).toEqual(expectedCmd.invocations);
    expect(tsFallbackCmd.riskSignals).toEqual(expectedCmd.riskSignals);

    // Record spawn count after first fallback and assert subsequent cooldown fallbacks do not respawn thrash.
    const spawnCountAfterFallback = bridge.getClient().spawnCount;
    const tsFallbackTree = await bridge.computeTreeHash(repo);
    expect(tsFallbackTree._engine).toBe('ts-fallback');
    expect(tsFallbackTree.treeOid).toBe(rustTree.treeOid); // Rust already verified == git write-tree
    expect(tsFallbackTree.treeOid).toBe((await tsComputeTreeHash(repo)).treeOid);

    const tsFallbackLog = await bridge.digestFile(logFile);
    expect(tsFallbackLog._engine).toBe('ts-fallback');

    expect(bridge.getClient().spawnCount).toBe(spawnCountAfterFallback);
    expect(bridge.getStats().tsFallback).toBe(3);
    expect(bridge.getStats().rust).toBe(2);

    // auto mode with missing sidecar binary also falls back transparently with matching TS semantics.
    const bridgeNoBin = track(createNativeBridge({
      sidecarPath: path.join(makeTmpDir(), 'no-binary-here'),
      env: { WB_NATIVE_ACCELERATION: 'auto' },
    }));
    const c2 = await bridgeNoBin.analyzeCommand('echo hello');
    expect(c2._engine).toBe('ts-fallback');
    expect(c2.invocations).toEqual(analyzeShellCommand('echo hello').invocations);
  }, 30_000);
});
