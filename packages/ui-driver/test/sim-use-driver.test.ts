import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { EventEmitter } from 'node:events';
import { PassThrough } from 'node:stream';
import type { ChildProcess } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { afterEach, describe, expect, it } from 'vitest';
import { SimUseDriver } from '../src/sim-use-driver.js';
import { parseSimUseOutline, parseSimUseOutputToOutline } from '../src/sim-use-outline.js';
import { SimUseSessionTracker } from '../src/sim-use-session.js';
import type { DriverExecFn, DeviceLease } from '../src/types.js';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const FIXTURES = path.resolve(HERE, '..', 'test-fixtures', 'sim-use');
const dirs: string[] = [];

afterEach(() => {
  const tmpReal = fs.realpathSync(os.tmpdir());
  while (dirs.length) {
    const d = dirs.pop()!;
    if (!fs.existsSync(d)) continue;
    const real = fs.realpathSync(d);
    if (real.startsWith(tmpReal + path.sep) && path.basename(real).startsWith('wb-sudrv-')) fs.rmSync(real, { recursive: true, force: true });
  }
});

function tempDir(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-sudrv-'));
  dirs.push(d);
  return d;
}

function lease(platform: 'ios' | 'android' = 'ios'): DeviceLease {
  return {
    leaseId: 'su-lease-1',
    deviceId: 'su-dev-1',
    nativeId: platform === 'ios' ? 'SIM-UDID-9999' : 'emulator-5554',
    platform,
    kind: platform === 'ios' ? 'simulator' : 'emulator',
    ownedByWorkbench: true,
    fencingToken: 1,
    status: 'active',
    cleanupPolicy: 'L1',
    expiresAt: Date.now() + 60_000,
    acquiredAt: Date.now(),
  };
}

describe('sim-use outline parser & session generation tracking', () => {
  it('parses text outline aliases/labels/frames and JSON outline sample', () => {
    const txt = fs.readFileSync(path.join(FIXTURES, 'outline-sample.txt'), 'utf8');
    const parsed = parseSimUseOutline(txt);
    expect(parsed.entries.length).toBe(4);
    expect(parsed.entries[0].alias).toBe('@1');
    expect(parsed.entries[0].label).toBe('toggle_persist');
    expect(parsed.screenPoints).toEqual({ width: 402, height: 874 });

    const jsonTxt = fs.readFileSync(path.join(FIXTURES, 'outline-sample.json'), 'utf8');
    const jp = parseSimUseOutputToOutline(jsonTxt);
    expect(jp.entries.length).toBe(2);
    expect(jp.screenPoints).toEqual({ width: 402, height: 874 });
  });

  it('SimUseSessionTracker bumps generation token on whole new screen and rejects old @N until fresh ui', () => {
    const tracker = new SimUseSessionTracker();
    const txt = fs.readFileSync(path.join(FIXTURES, 'outline-sample.txt'), 'utf8');
    const r1 = tracker.recordObservation('dev1', txt);
    expect(tracker.checkRefFresh('dev1', '@1', r1.token).ok).toBe(true);

    tracker.noteWholeNewScreen('dev1');
    expect(tracker.currentToken('dev1')).not.toBe(r1.token);
    const chk = tracker.checkRefFresh('dev1', '@1', r1.token);
    expect(chk.ok).toBe(false);

    // Fresh ui re-observation binds new generation.
    const r2 = tracker.recordObservation('dev1', txt);
    expect(r2.generation).toBeGreaterThan(r1.generation);
    expect(tracker.checkRefFresh('dev1', '@1', r2.token).ok).toBe(true);
    expect(tracker.checkRefFresh('dev1', '@1', r1.token).ok).toBe(false);
  });
});

describe('SimUseDriver action mapping & stale ref local rejection', () => {
  it('passes --device on every sim-use CLI, passes --expect/--expect-gone with spaces as single elements and handles stale @N without CLI', async () => {
    const calls: string[][] = [];
    const outlineTxt = fs.readFileSync(path.join(FIXTURES, 'outline-sample.txt'), 'utf8');
    const exec: DriverExecFn = async (argv) => {
      calls.push(argv);
      if (argv[1] === 'ui') return { exitCode: 0, stdout: outlineTxt, stderr: '' };
      return { exitCode: 0, stdout: 'ok changed', stderr: '' };
    };
    const driver = new SimUseDriver({ exec });
    const l = lease('ios');

    // Tap @1 before any observe -> rejected locally with staleRef=true and 0 CLI calls.
    const rStale0 = await driver.act(l, { kind: 'tap', ref: '@1' });
    expect(rStale0.staleRef).toBe(true);
    expect(calls.length).toBe(0);

    const obs = await driver.observe(l);
    expect(obs.outlineToken).toBeTruthy();
    calls.length = 0;

    const tapOk = await driver.act(l, { kind: 'tap', ref: '@1' });
    expect(tapOk.verdict).toBe('confirmed');
    expect(calls.length).toBe(1);
    expect(calls[0][0]).toBe('sim-use');
    expect(calls[0]).toContain('--device');
    expect(calls[0][calls[0].indexOf('--device') + 1]).toBe(l.nativeId);

    // Whole new screen arrives in command output -> old @1 binding invalidated locally.
    const afterWhole = await driver.act(l, { kind: 'tap', label: 'Navigate somewhere' });
    void afterWhole;
    const driver2 = new SimUseDriver({
      exec: async (argv) => {
        calls.push(argv);
        if (argv[1] === 'ui') return { exitCode: 0, stdout: outlineTxt, stderr: '' };
        return { exitCode: 0, stdout: '--- whole new screen ---\nScreen changed significantly', stderr: '' };
      },
    });
    await driver2.observe(l);
    await driver2.act(l, { kind: 'tap', label: 'Go to page two' });
    calls.length = 0;
    const staleAfterWhole = await driver2.act(l, { kind: 'tap', ref: '@2' });
    expect(staleAfterWhole.staleRef).toBe(true);
    expect(calls.length).toBe(0);

    // Expect flags on fresh driver (label action not blocked by stale ref).
    const callsExp: string[][] = [];
    const driver3 = new SimUseDriver({
      exec: async (argv) => {
        callsExp.push(argv);
        return { exitCode: 0, stdout: 'tapped', stderr: '' };
      },
    });
    await driver3.act(l, {
      kind: 'tap',
      label: 'nav_detail',
      expect: 'DETAIL_OK label with spaces',
      expectGone: 'OLD TITLE with spaces',
    });
    expect(callsExp.length).toBe(1);
    const argv = callsExp[0];
    expect(argv[argv.indexOf('--expect') + 1]).toBe('DETAIL_OK label with spaces');
    expect(argv[argv.indexOf('--expect-gone') + 1]).toBe('OLD TITLE with spaces');
    expect(argv[argv.indexOf('--device') + 1]).toBe(l.nativeId);
  });

  it('non-retry verdict on "The action was sent once" phrase with spy count = 1', async () => {
    let callCount = 0;
    const exec: DriverExecFn = async () => {
      callCount += 1;
      return { exitCode: 1, stdout: 'The action was sent once, but the expected label did not appear within timeout.', stderr: '' };
    };
    const driver = new SimUseDriver({ exec });
    const res = await driver.act(lease(), { kind: 'tap', label: 'Submit Form' });
    expect(['sent_no_change', 'not_settled', 'result_unknown']).toContain(res.verdict);
    expect(res.verdict).not.toBe('confirmed');
    expect(callCount).toBe(1);
  });

  it('Unicode input chooses type on Android and paste on iOS Simulator', async () => {
    const calls: string[][] = [];
    const exec: DriverExecFn = async (argv) => { calls.push(argv); return { exitCode: 0, stdout: 'ok', stderr: '' }; };
    const driver = new SimUseDriver({ exec });
    await driver.act(lease('android'), { kind: 'type_text', text: '中文 hello' });
    expect(calls[0][0]).toBe('sim-use');
    expect(calls[0][1]).toBe('type');

    await driver.act(lease('ios'), { kind: 'type_text', text: '中文 hello' });
    expect(calls[1][1]).toBe('paste');
  });
});

describe('crash awareness stops queued taps immediately without relaunch or tapping dialog', () => {
  it('crash output on first tap cancels subsequent queued taps (only first tap CLI sent)', async () => {
    const calls: string[][] = [];
    const exec: DriverExecFn = async (argv) => {
      calls.push(argv);
      if (argv[1] === 'tap') {
        return {
          exitCode: 0,
          stdout: '================ PROCESS DISAPPEARED ================\ncom.example.wbtoy (pid 4321) was alive at the previous command and is GONE now.\n',
          stderr: '',
        };
      }
      return { exitCode: 0, stdout: 'ok', stderr: '' };
    };
    const driver = new SimUseDriver({ exec });
    const l = lease('ios');

    // Queue three taps concurrently without awaiting between them.
    const p1 = driver.act(l, { kind: 'tap', label: 'Crash trigger' });
    const p2 = driver.act(l, { kind: 'tap', label: 'Next tap A' });
    const p3 = driver.act(l, { kind: 'tap', label: 'Next tap B' });
    const [r1, r2, r3] = await Promise.all([p1, p2, p3]);

    expect(r1.verdict).toBe('crash_detected');
    expect(r1.crashDetected).toBe(true);
    expect(r2.verdict).toBe('crash_detected');
    expect(r3.verdict).toBe('crash_detected');
    expect(r2.crashDetected).toBe(true);

    const tapCalls = calls.filter((a) => a[1] === 'tap');
    expect(tapCalls.length).toBe(1);
    expect(calls.some((a) => a.includes('launch'))).toBe(false);
  });
});

describe('SimUseDriver capture video_stop SIGTERM only and screenshot --device', () => {
  class FakeVideoChild extends EventEmitter {
    pid: number;
    stdout = new PassThrough();
    stderr = new PassThrough();
    exitCode: number | null = null;
    onTerm: (() => void) | null = null;
    constructor(pid: number) { super(); this.pid = pid; }
    kill(signal: NodeJS.Signals): boolean {
      this.emit('killed', signal);
      if (signal === 'SIGTERM') {
        queueMicrotask(() => {
          this.onTerm?.();
          this.exitCode = 0;
          this.emit('exit', 0, 'SIGTERM');
          this.emit('close', 0, 'SIGTERM');
        });
      }
      return true;
    }
  }

  it('starts record-video with --device, stops with exact SIGTERM only (never SIGKILL) and hashes finalized file', async () => {
    const dir = tempDir();
    const spawnArgvs: string[][] = [];
    let recChild: FakeVideoChild | null = null;
    let outFile = '';
    const signals: Array<{ pid: number; signal: string }> = [];

    const spawnImpl = (argv: string[]) => {
      spawnArgvs.push(argv);
      outFile = argv[argv.indexOf('--output') + 1];
      recChild = new FakeVideoChild(4242);
      recChild.onTerm = () => {
        fs.writeFileSync(outFile, 'FAKE_MP4_FINALIZED_CONTAINER');
      };
      return recChild as unknown as ChildProcess;
    };

    const exec: DriverExecFn = async (argv) => {
      if (argv[1] === 'screenshot') {
        fs.writeFileSync(argv[argv.indexOf('--output') + 1], 'PNG');
      }
      return { exitCode: 0, stdout: '', stderr: '' };
    };

    const driver = new SimUseDriver({
      exec,
      spawnImpl,
      tmpDir: dir,
      killFn: (pid, sig) => {
        signals.push({ pid, signal: sig });
        // Simulate SIGTERM delivery to our fake child.
        recChild?.kill(sig);
      },
    });

    const l = lease('ios');
    await driver.capture(l, 'video_start');
    expect(spawnArgvs.length).toBe(1);
    expect(spawnArgvs[0][1]).toBe('record-video');
    expect(spawnArgvs[0]).toContain('--device');
    expect(spawnArgvs[0][spawnArgvs[0].indexOf('--device') + 1]).toBe(l.nativeId);

    const stop = await driver.capture(l, 'video_stop');
    expect(signals).toEqual([{ pid: 4242, signal: 'SIGTERM' }]);
    expect(signals.some((s) => s.signal === 'SIGKILL')).toBe(false);
    expect(stop.sizeBytes).toBe(Buffer.byteLength('FAKE_MP4_FINALIZED_CONTAINER'));
    expect(stop.sha256).toMatch(/^[0-9a-f]{64}$/);

    await driver.capture(l, 'screenshot');
  });
});
