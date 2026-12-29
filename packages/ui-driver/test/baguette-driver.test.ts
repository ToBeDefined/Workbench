import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { EventEmitter } from 'node:events';
import type { ChildProcess } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { afterEach, describe, expect, it } from 'vitest';
import { BaguetteDriver } from '../src/baguette-driver.js';
import { BaguetteSession, BaguetteSessionPool } from '../src/baguette-session.js';
import { parseBaguetteDescribeUi } from '../src/baguette-map.js';
import type { DriverExecFn, DeviceLease } from '../src/types.js';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const FIXTURES = path.resolve(HERE, '..', 'test-fixtures', 'baguette');
const dirs: string[] = [];

afterEach(() => {
  const tmpReal = fs.realpathSync(os.tmpdir());
  while (dirs.length) {
    const d = dirs.pop()!;
    if (!fs.existsSync(d)) continue;
    const real = fs.realpathSync(d);
    if (real.startsWith(tmpReal + path.sep) && path.basename(real).startsWith('wb-bagdrv-')) fs.rmSync(real, { recursive: true, force: true });
  }
});

function tempDir(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-bagdrv-'));
  dirs.push(d);
  return d;
}

function lease(nativeId = 'SIM-LEASE-UDID-1'): DeviceLease {
  return {
    leaseId: 'l-1',
    deviceId: 'dev-1',
    nativeId,
    platform: 'ios',
    kind: 'simulator',
    ownedByWorkbench: true,
    fencingToken: 1,
    status: 'active',
    cleanupPolicy: 'L1',
    expiresAt: Date.now() + 60_000,
    acquiredAt: Date.now(),
  };
}

class FakePipeChild extends EventEmitter {
  pid: number;
  stdout = new EventEmitter();
  stderr = new EventEmitter();
  exitCode: number | null = null;
  killed = false;
  stdinLines: string[] = [];
  onWrite?: (line: string, child: FakePipeChild) => void;
  stdin = {
    write: (line: string, cb?: (err?: Error | null) => void) => {
      this.stdinLines.push(line);
      queueMicrotask(() => {
        this.onWrite?.(line, this);
        cb?.(null);
      });
      return true;
    },
    end: () => { /* noop */ },
  };
  constructor(pid: number) { super(); this.pid = pid; }
  kill(sig = 'SIGTERM'): boolean {
    this.killed = true;
    if (this.exitCode === null) {
      this.exitCode = 0;
      queueMicrotask(() => {
        this.emit('exit', this.exitCode, sig);
        this.emit('close', this.exitCode, sig);
      });
    }
    return true;
  }
  pushStdout(obj: unknown) { this.stdout.emit('data', JSON.stringify(obj) + '\n'); }
  pushStderr(text: string) { this.stderr.emit('data', text + '\n'); }
}

describe('BaguetteDriver observe and argv discipline', () => {
  it('maps label tap with --udid, space-containing label as one argv element and --touch only for mode touch', async () => {
    const dir = tempDir();
    const shortJson = fs.readFileSync(path.join(FIXTURES, 'describe-short.json'), 'utf8');
    const execCalls: string[][] = [];
    const exec: DriverExecFn = async (argv) => {
      execCalls.push(argv);
      return { exitCode: 0, stdout: argv[1] === 'tap' ? JSON.stringify({ ok: true, changed: true, ...JSON.parse(shortJson) }) : shortJson, stderr: '' };
    };
    const driver = new BaguetteDriver({ exec, tmpDir: dir, useSessionForGestures: false });
    const l = lease();
    const parsedShort = parseBaguetteDescribeUi(shortJson);
    expect(parsedShort.affordances.length).toBeGreaterThan(0);
    await driver.observe(l);

    const tapRes = await driver.act(l, { kind: 'tap', label: 'Save 设置 Label', mode: 'accessibility' });
    expect(tapRes.verdict).toBe('confirmed');
    const tapArgv = execCalls.find((a) => a[1] === 'tap')!;
    expect(tapArgv).toContain('Save 设置 Label');
    expect(tapArgv.filter((x) => x === 'Save 设置 Label').length).toBe(1);
    expect(tapArgv).not.toContain('--touch');
    expect(tapArgv).toContain('--then-describe-ui');

    await driver.act(l, { kind: 'tap', label: 'Physical touch tap', mode: 'touch' });
    const touchArgv = execCalls.filter((a) => a[1] === 'tap')[1];
    expect(touchArgv).toContain('--touch');

    // All baguette binary invocations explicitly pass `--udid <lease.nativeId>`.
    for (const argv of execCalls) {
      if (argv[0] === 'baguette') {
        expect(argv).toContain('--udid');
        expect(argv[argv.indexOf('--udid') + 1]).toBe('SIM-LEASE-UDID-1');
      }
    }
  });

  it('coordinate gestures require explicit screen width/height device points and never send without them', async () => {
    const execCalls: string[][] = [];
    const exec: DriverExecFn = async (argv) => {
      execCalls.push(argv);
      return { exitCode: 0, stdout: '{}', stderr: '' };
    };
    const driver = new BaguetteDriver({ exec, useSessionForGestures: false });
    const l = lease();
    await expect(driver.act(l, { kind: 'tap', x: 100, y: 200 })).rejects.toThrow(/MISSING_SCREEN_POINTS|screen width/);
    expect(execCalls.length).toBe(0);

    // Seed screen points via full/short describe with screen object.
    const withScreen = JSON.stringify({ screen: { width: 402, height: 874 }, affordances: [] });
    const exec2: DriverExecFn = async (argv) => {
      execCalls.push(argv);
      return { exitCode: 0, stdout: withScreen, stderr: '' };
    };
    const d2 = new BaguetteDriver({ exec: exec2, useSessionForGestures: false });
    await d2.observe(l);
    execCalls.length = 0;
    await d2.act(l, { kind: 'tap', x: 50, y: 80 });
    expect(execCalls.length).toBe(1);
    expect(execCalls[0]).toEqual(expect.arrayContaining(['--x', '50', '--y', '80', '--width', '402', '--height', '874']));
  });

  it('launch uses --relaunch --then-describe-ui, terminate uses simctl terminate and non-ASCII uses paste with readback', async () => {
    const dir = tempDir();
    const execCalls: string[][] = [];
    const exec: DriverExecFn = async (argv) => {
      execCalls.push(argv);
      if (argv[1] === 'describe-ui') {
        return {
          exitCode: 0,
          stdout: JSON.stringify({ screen: { width: 402, height: 874 }, values: { field1: 'café 中文' }, text: ['café 中文'], affordances: [{ label: 'field1', value: 'café 中文' }] }),
          stderr: '',
        };
      }
      return { exitCode: 0, stdout: JSON.stringify({ ok: true }), stderr: '' };
    };
    const driver = new BaguetteDriver({ exec, tmpDir: dir, useSessionForGestures: false });
    const l = lease();

    await driver.act(l, { kind: 'launch_app', bundleId: 'com.example.wbtoy', restart: true });
    const launchArgv = execCalls.find((a) => a[1] === 'launch')!;
    expect(launchArgv).toContain('--relaunch');
    expect(launchArgv).toContain('--then-describe-ui');
    expect(launchArgv).toContain('--bundle-id');
    expect(launchArgv[launchArgv.indexOf('--bundle-id') + 1]).toBe('com.example.wbtoy');

    const pRes = await driver.act(l, { kind: 'type_text', text: 'café 中文' });
    const pasteCall = execCalls.find((a) => a[1] === 'paste')!;
    expect(pasteCall).toBeDefined();
    expect(pasteCall[pasteCall.indexOf('--text') + 1]).toBe('café 中文');
    expect(execCalls.some((a) => a[1] === 'type' && a.includes('café 中文'))).toBe(false);
    expect(pRes.verdict).toBe('confirmed');

    await driver.act(l, { kind: 'terminate_app', bundleId: 'com.example.wbtoy' });
    expect(execCalls.some((a) => a[0] === 'xcrun' && a[1] === 'simctl' && a[2] === 'terminate' && a[3] === 'SIM-LEASE-UDID-1')).toBe(true);
  });
});

describe('BaguetteDriver no-blind-retry on changed:false and ambiguous label', () => {
  it('maps changed:false with used touch and visible names to sent_no_change and sends tap exactly once', async () => {
    const shortJson = fs.readFileSync(path.join(FIXTURES, 'describe-short.json'), 'utf8');
    const noChange = fs.readFileSync(path.join(FIXTURES, 'tap-changed-false.json'), 'utf8');
    let tapCount = 0;
    const exec: DriverExecFn = async (argv) => {
      if (argv[1] === 'tap') tapCount += 1;
      return { exitCode: 0, stdout: argv[1] === 'tap' ? noChange : shortJson, stderr: '' };
    };
    const driver = new BaguetteDriver({ exec, useSessionForGestures: false });
    const res = await driver.act(lease(), { kind: 'tap', label: 'toggle_persist', mode: 'touch' });
    expect(res.verdict).toBe('sent_no_change');
    expect(res.changed).toBe(false);
    expect(res.used).toBe('touch');
    expect(res.hint).toMatch(/not retried|once/i);
    expect(res.visibleNames).toContain('toggle_persist');
    expect(tapCount).toBe(1);
  });

  it('maps ambiguous label response to sent_no_change with candidate visibleNames and 0 retry', async () => {
    const ambiguous = fs.readFileSync(path.join(FIXTURES, 'tap-ambiguous.json'), 'utf8');
    let tapCount = 0;
    const exec: DriverExecFn = async (argv) => {
      if (argv[1] === 'tap') tapCount += 1;
      return { exitCode: 1, stdout: ambiguous, stderr: '' };
    };
    const driver = new BaguetteDriver({ exec, useSessionForGestures: false });
    const res = await driver.act(lease(), { kind: 'tap', label: 'Save' });
    expect(res.verdict).toBe('sent_no_change');
    expect(res.visibleNames).toContain('Save draft');
    expect(res.visibleNames).toContain('Save settings');
    expect(tapCount).toBe(1);
  });
});

describe('BaguetteSession persistent process protocol, crash recovery and lease release close', () => {
  it('ignores stderr noise, correlates NDJSON acks, rejects pending on mid-flight exit and reconnects on next call', async () => {
    const spawned: FakePipeChild[] = [];
    let spawnCount = 0;
    const spawnImpl = (_argv: string[]) => {
      spawnCount += 1;
      const pid = 7000 + spawnCount;
      const c = new FakePipeChild(pid);
      c.onWrite = (line, self) => {
        const env = JSON.parse(line) as { type: string; label?: string };
        if (env.label === 'CRASH_NOW') {
          // Simulate process dying before replying.
          queueMicrotask(() => {
            c.exitCode = 1;
            c.emit('exit', 1, null);
          });
          return;
        }
        self.pushStderr('INFO baguette diagnostics log line (not protocol)');
        self.pushStdout({ ok: true, type: 'tap', labelSeen: env.label ?? null });
      };
      spawned.push(c);
      return c as unknown as ChildProcess;
    };

    const session = new BaguetteSession('SIM-LEASE-UDID-1', { spawnImpl });
    const r1 = await session.send({ type: 'tap', label: 'first' });
    const r2 = await session.send({ type: 'tap', label: 'second' });
    expect(spawnCount).toBe(1);
    expect(r1.labelSeen).toBe('first');
    expect(r2.labelSeen).toBe('second');

    await expect(session.send({ type: 'tap', label: 'CRASH_NOW' })).rejects.toThrow(/BAGUETTE_SESSION_EXITED|exited/i);

    const rAfter = await session.send({ type: 'tap', label: 'after-crash' });
    expect(spawnCount).toBe(2);
    expect(rAfter.labelSeen).toBe('after-crash');
    session.close();

    // Session pool release on lease release closes per-device session.
    const pool = new BaguetteSessionPool({ spawnImpl });
    await pool.send('SIM-LEASE-UDID-1', { type: 'tap', label: 'p1' });
    expect(pool.activeSessionCount).toBe(1);
    pool.releaseDevice('SIM-LEASE-UDID-1');
    expect(pool.activeSessionCount).toBe(0);
  });
});

describe('BaguetteDriver screenshot nudge retry, expired lease and zero repair calls', () => {
  it('screenshot timeout triggers one nudge then one retry and succeeds; double timeout throws inconclusive', async () => {
    const dir = tempDir();
    let shotCount = 0;
    const execOkRetry: DriverExecFn = async (argv) => {
      if (argv[1] === 'screenshot') {
        shotCount += 1;
        if (shotCount === 1) return { exitCode: 1, stdout: '', stderr: 'Failure.timeout' };
        const outIdx = argv.indexOf('--output');
        fs.writeFileSync(argv[outIdx + 1], Buffer.from([0x89, 0x50, 0x4e, 0x47, 1, 2, 3]));
        return { exitCode: 0, stdout: '', stderr: '' };
      }
      return { exitCode: 0, stdout: '{}', stderr: '' };
    };
    const d1 = new BaguetteDriver({ exec: execOkRetry, tmpDir: dir });
    const cap = await d1.capture(lease(), 'screenshot');
    expect(shotCount).toBe(2);
    expect(cap.sizeBytes).toBe(7);
    expect(cap.sha256).toMatch(/^[0-9a-f]{64}$/);

    shotCount = 0;
    const execFailBoth: DriverExecFn = async (argv) => {
      if (argv[1] === 'screenshot') shotCount += 1;
      return { exitCode: 1, stdout: '', stderr: 'Failure.timeout' };
    };
    const d2 = new BaguetteDriver({ exec: execFailBoth, tmpDir: dir });
    try {
      await d2.capture(lease(), 'screenshot');
      throw new Error('should throw inconclusive');
    } catch (e) {
      expect((e as { code?: string }).code).toBe('SCREENSHOT_TIMEOUT_INCONCLUSIVE');
      expect((e as { details?: { status?: string } }).details?.status).toBe('inconclusive');
    }
    expect(shotCount).toBe(2);
  });

  it('expired lease rejects act/observe without any command and driver source never contains heal command', async () => {
    let calls = 0;
    const exec: DriverExecFn = async () => { calls += 1; return { exitCode: 0, stdout: '{}', stderr: '' }; };
    const driver = new BaguetteDriver({ exec });
    const expired = lease('EXPIRED-UDID');
    expired.expiresAt = Date.now() - 10_000;
    await expect(driver.act(expired, { kind: 'tap', label: 'X' })).rejects.toThrow(/expired/i);
    await expect(driver.observe(expired)).rejects.toThrow(/expired/i);
    expect(calls).toBe(0);

    const srcDir = path.resolve(HERE, '..', 'src');
    for (const f of ['baguette-driver.ts', 'baguette-map.ts', 'baguette-session.ts']) {
      const src = fs.readFileSync(path.join(srcDir, f), 'utf8');
      expect(src.includes("'heal'"), `${f} must not reference heal subcommand`).toBe(false);
      expect(src.includes('"heal"'), `${f} must not reference heal subcommand`).toBe(false);
    }
  });
});

describe('BaguetteDriver setCondition relaunch semantics', () => {
  it('returns requiresRelaunch true on first network/motion arm and false on subsequent network set', async () => {
    const exec: DriverExecFn = async () => ({ exitCode: 0, stdout: '', stderr: '' });
    const driver = new BaguetteDriver({ exec });
    const l = lease();
    expect(await driver.setCondition(l, { kind: 'network', network: '3g' })).toEqual({ requiresRelaunch: true });
    expect(await driver.setCondition(l, { kind: 'network', network: 'wifi' })).toEqual({ requiresRelaunch: false });
    expect(await driver.setCondition(l, { kind: 'location', location: { latitude: 1, longitude: 2 } })).toEqual({ requiresRelaunch: false });
  });
});
