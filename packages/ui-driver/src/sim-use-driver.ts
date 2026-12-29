import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import { spawn, execFile } from 'node:child_process';
import type { ChildProcess } from 'node:child_process';
import { UiActionSchema, UiActionResultSchema } from '@wb/contracts/devices';
import type {
  UiDriver,
  UiDriverKind,
  UiAction,
  UiObservation,
  UiActionResult,
  UiCaptureKind,
  UiCaptureResult,
  DeviceTarget,
  DeviceLease,
  ObserveOptions,
  ActOptions,
} from '@wb/contracts/devices';
import { assertLeaseValid } from './capability-guard.js';
import type { DriverExecFn, DriverExecResult } from './types.js';
import { UiDriverError } from './types.js';
import {
  parseSimUseOutputToOutline,
  buildSimUseObservation,
} from './sim-use-outline.js';
import { SimUseSessionTracker } from './sim-use-session.js';
import { isAsciiText } from './baguette-map.js';

export interface SimUseDriverOptions {
  exec?: DriverExecFn;
  bin?: string;
  adbPath?: string;
  tmpDir?: string;
  now?: () => number;
  sleep?: (ms: number) => Promise<void>;
  spawnImpl?: (argv: string[]) => ChildProcess;
  killFn?: (pid: number, signal: NodeJS.Signals) => void;
  tracker?: SimUseSessionTracker;
}

interface SimUseRecording {
  child: ChildProcess;
  pid: number;
  path: string;
  exited: Promise<void>;
  stderrTail: string;
}

function defaultExec(bin: string): DriverExecFn {
  return (argv, opts) =>
    new Promise<DriverExecResult>((resolve) => {
      const real = bin !== 'sim-use' && argv[0] === 'sim-use' ? [bin, ...argv.slice(1)] : argv;
      execFile(real[0], real.slice(1), {
        timeout: opts?.timeoutMs ?? 20_000,
        maxBuffer: 32 * 1024 * 1024,
        shell: false,
        windowsHide: true,
      }, (err, stdout, stderr) => {
        const e = err as (Error & { code?: unknown; killed?: boolean; stdout?: string; stderr?: string }) | null;
        resolve({
          exitCode: !err ? 0 : typeof e?.code === 'number' ? e.code : -1,
          stdout: String(stdout ?? e?.stdout ?? ''),
          stderr: String(stderr ?? e?.stderr ?? ''),
          timedOut: Boolean(e?.killed),
        });
      });
    });
}

function classifySimUseVerdict(argv: string[], r: DriverExecResult): { verdict: UiActionResult['verdict']; hint?: string; ok: boolean } {
  const out = `${r.stdout}\n${r.stderr}`;
  if (r.exitCode !== 0) {
    if (/unknown option.*expect|unrecognized option.*expect/i.test(out)) {
      return { verdict: 'not_settled', ok: false, hint: 'CLI rejected --expect flag on this sim-use version; verify via observe()' };
    }
    if (/timeout|timed out|not found|no match|0 matches/i.test(out)) {
      return { verdict: 'not_settled', ok: false, hint: out.trim().slice(0, 600) };
    }
    if (/The action was sent once|sent once/i.test(out)) {
      return { verdict: 'sent_no_change', ok: false, hint: 'Action was sent once but failed expectation; not retried' };
    }
    return { verdict: 'result_unknown', ok: false, hint: (out.trim() || `sim-use exited ${r.exitCode}`).slice(0, 600) };
  }

  if (/not settled|did not settle|didn't settle/i.test(out)) {
    return { verdict: 'not_settled', ok: false, hint: 'sim-use reported screen not settled; re-read ui before next action' };
  }
  if (/The action was sent once|sent once|sent, no change|changed["']?\s*[:=]\s*false/i.test(out)) {
    return { verdict: 'sent_no_change', ok: false, hint: 'sim-use: action sent once without confirmed change; not auto-retried, observe first' };
  }
  if (/result unknown|result_unknown|unknown result/i.test(out)) {
    return { verdict: 'result_unknown', ok: false, hint: 'sim-use: action result unknown; do not blind-retry' };
  }

  if (argv.includes('--expect') || argv.includes('--expect-gone')) {
    return { verdict: 'confirmed', ok: true };
  }
  return { verdict: 'confirmed', ok: true };
}

export class SimUseDriver implements UiDriver {
  readonly kind: UiDriverKind = 'sim-use';
  readonly tracker: SimUseSessionTracker;
  private readonly opts: SimUseDriverOptions;
  private readonly execFn: DriverExecFn;
  private readonly queues = new Map<string, Promise<unknown>>();
  private readonly screenPointsByDevice = new Map<string, { width: number; height: number }>();
  private readonly recordings = new Map<string, SimUseRecording>();

  constructor(opts: SimUseDriverOptions = {}) {
    this.opts = opts;
    this.execFn = opts.exec ?? defaultExec(opts.bin ?? 'sim-use');
    this.tracker = opts.tracker ?? new SimUseSessionTracker();
  }

  supports(target: DeviceTarget): boolean {
    return target.platform === 'ios' || target.platform === 'android';
  }

  private now(): number {
    return this.opts.now ? this.opts.now() : Date.now();
  }

  private sleep(ms: number): Promise<void> {
    return this.opts.sleep ? this.opts.sleep(ms) : new Promise((r) => setTimeout(r, ms));
  }

  private async run(argv: string[], opts?: { timeoutMs?: number }): Promise<DriverExecResult> {
    const bin = this.opts.bin && this.opts.bin !== 'sim-use' && argv[0] === 'sim-use' ? [this.opts.bin, ...argv.slice(1)] : argv;
    return this.execFn(bin, opts);
  }

  private enqueueForDevice<T>(deviceId: string, fn: () => Promise<T>): Promise<T> {
    const prev = this.queues.get(deviceId) ?? Promise.resolve();
    const next = prev.then(fn, fn);
    this.queues.set(deviceId, next.then(() => undefined, () => undefined));
    return next;
  }

  releaseLease(lease: DeviceLease): void {
    this.tracker.resetDevice(lease.nativeId);
    this.screenPointsByDevice.delete(lease.nativeId);
  }

  resetCrashState(lease: DeviceLease): void {
    this.tracker.clearCrashBaseline(lease.nativeId);
  }

  async observe(lease: DeviceLease, opts: ObserveOptions = {}): Promise<UiObservation> {
    assertLeaseValid(lease, { now: this.now() });
    const argv = ['sim-use', 'ui', '--device', lease.nativeId, '--json', '--no-raw'];
    const r = await this.run(argv, { timeoutMs: opts.timeoutMs ?? 15_000 });
    const combined = `${r.stdout}\n${r.stderr}`;
    this.tracker.inspectCommandOutput(lease.nativeId, combined);

    if (r.exitCode !== 0 && !this.tracker.isCrashLatched(lease.nativeId)) {
      throw new UiDriverError('SIM_USE_UI_FAILED', `sim-use ui failed (exit ${r.exitCode}): ${combined.slice(0, 400)}`);
    }

    const parsed = parseSimUseOutputToOutline(r.exitCode !== 0 && this.tracker.isCrashLatched(lease.nativeId) ? `${r.stderr}\n${r.stdout}` : r.stdout);
    const token = this.tracker.currentToken(lease.nativeId) ?? this.tracker.recordObservation(lease.nativeId, parsed).token;
    const obs = buildSimUseObservation(parsed, token, opts.maxOutlineBytes);
    if (parsed.screenPoints) this.screenPointsByDevice.set(lease.nativeId, parsed.screenPoints);
    return obs;
  }

  async act(lease: DeviceLease, actionInput: UiAction, opts: ActOptions = {}): Promise<UiActionResult> {
    assertLeaseValid(lease, { now: this.now() });
    const action = UiActionSchema.parse(actionInput);
    if (action.kind === 'wait') return this.actWait(lease, action, opts);

    return this.enqueueForDevice(lease.nativeId, async () => {
      assertLeaseValid(lease, { now: this.now() });
      const baseResult = (verdict: UiActionResult['verdict'], fields: Partial<UiActionResult> = {}): UiActionResult =>
        UiActionResultSchema.parse({
          verdict,
          ok: verdict === 'confirmed',
          crashDetected: verdict === 'crash_detected',
          ...fields,
        });

      if (this.tracker.isCrashLatched(lease.nativeId)) {
        return baseResult('crash_detected', {
          ok: false,
          crashDetected: true,
          summary: 'action cancelled: crash previously detected on this device; automation halted (no relaunch or click)',
          hint: 'Inspect crash screenshot/logs before starting a fresh verification session.',
        });
      }

      if (action.kind === 'tap' && action.ref && action.ref.startsWith('@')) {
        const token = (action as unknown as { outlineToken?: string }).outlineToken;
        const chk = this.tracker.checkRefFresh(lease.nativeId, action.ref, token);
        if (!chk.ok) {
          return baseResult('result_unknown', {
            ok: false,
            staleRef: true,
            summary: chk.reason,
            hint: 'Re-run observe() to obtain fresh @N aliases before acting.',
          });
        }
      }

      // launch/terminate/install reset crash baseline intentionally via lifecycle adapter below.
      const isLifecycle = action.kind === 'launch_app' || action.kind === 'terminate_app' || action.kind === 'install_app';
      if (isLifecycle) return this.actLifecycle(lease, action, baseResult);

      const argv = this.buildActionArgv(lease, action);
      const timeoutMs = opts.timeoutMs ?? 20_000;
      const r = await this.run(argv, { timeoutMs });
      const combined = `${r.stdout}\n${r.stderr}`;
      const signals = this.tracker.inspectCommandOutput(lease.nativeId, combined);

      if (signals.crashDetected || this.tracker.isCrashLatched(lease.nativeId) && r.exitCode !== 0 && /crash/i.test(combined)) {
        this.tracker.markCrash(lease.nativeId, combined.slice(0, 800));
        return baseResult('crash_detected', {
          ok: false,
          crashDetected: true,
          summary: 'sim-use reported process disappearance or crash dialog; stopping immediately without tapping dialog or relaunching',
        });
      }

      const cls = classifySimUseVerdict(argv, r);
      return baseResult(cls.verdict, {
        ok: cls.ok,
        summary: `${action.kind} -> ${cls.verdict}`,
        ...(cls.hint !== undefined ? { hint: cls.hint } : {}),
        ...(action.kind === 'tap' && cls.verdict !== 'confirmed' ? { staleRef: false } : {}),
      });
    });
  }

  private buildActionArgv(lease: DeviceLease, action: UiAction): string[] {
    const deviceArgs = ['--device', lease.nativeId];
    const base = 'sim-use';

    switch (action.kind) {
      case 'tap': {
        const target: string[] = [];
        if (action.ref && (action.ref.startsWith('@') || action.ref.startsWith('#'))) {
          target.push(action.ref);
        } else if (action.label) {
          target.push('--label', action.label);
        } else if (action.ref) {
          target.push('--id', action.ref);
        } else if (action.x !== undefined && action.y !== undefined) {
          target.push('-x', String(action.x), '-y', String(action.y));
        }
        const expectArgs: string[] = [];
        if (action.expect !== undefined) expectArgs.push('--expect', action.expect);
        if (action.expectGone !== undefined) expectArgs.push('--expect-gone', action.expectGone);
        const waitArgs = action.timeoutMs !== undefined && (action.label || (action.ref && !action.ref.startsWith('@')))
          ? ['--wait-timeout', String(action.timeoutMs / 1000)]
          : [];
        return [base, 'tap', ...target, ...expectArgs, ...waitArgs, ...deviceArgs];
      }

      case 'type_text': {
        if (lease.platform === 'android') {
          return [base, 'type', action.text, ...deviceArgs];
        }
        if (isAsciiText(action.text)) {
          return [base, 'type', action.text, ...deviceArgs];
        }
        return [base, 'paste', action.text, ...deviceArgs];
      }

      case 'press_button':
        return [base, 'button', action.button, ...deviceArgs];

      case 'swipe': {
        const pts = swipeCoordsForSimUse(action, this.screenPointsByDevice.get(lease.nativeId));
        return [base, 'swipe', '--from', `${pts.sx},${pts.sy}`, '--to', `${pts.ex},${pts.ey}`, ...deviceArgs];
      }

      case 'scroll': {
        if (lease.platform === 'android') {
          return [base, 'android', 'scroll', '--direction', action.direction, ...deviceArgs];
        }
        const sp = this.screenPointsByDevice.get(lease.nativeId) ?? { width: 390, height: 844 };
        const up = action.direction === 'up';
        const sx = Math.round(sp.width / 2);
        const sy = Math.round(sp.height * (up ? 0.7 : 0.3));
        const ey = Math.round(sp.height * (up ? 0.3 : 0.7));
        return [base, 'swipe', '--from', `${sx},${sy}`, '--to', `${sx},${ey}`, ...deviceArgs];
      }

      default:
        throw new UiDriverError('INVALID_ACTION_INPUT', `unsupported sim-use action kind ${(action as { kind: string }).kind}`);
    }
  }

  private async actLifecycle(
    lease: DeviceLease,
    action: Extract<UiAction, { kind: 'launch_app' | 'terminate_app' | 'install_app' }>,
    baseResult: (verdict: UiActionResult['verdict'], fields?: Partial<UiActionResult>) => UiActionResult,
  ): Promise<UiActionResult> {
    let cmd: string[];
    if (lease.platform === 'ios') {
      if (action.kind === 'launch_app') {
        const bundleId = action.bundleId ?? action.appId ?? action.applicationId;
        if (!bundleId) throw new UiDriverError('INVALID_INPUT', 'launch_app requires bundleId');
        cmd = ['xcrun', 'simctl', 'launch', ...(action.restart !== false ? ['--terminate-running-process'] : []), lease.nativeId, bundleId];
      } else if (action.kind === 'terminate_app') {
        const bundleId = action.bundleId ?? action.appId ?? action.applicationId;
        if (!bundleId) throw new UiDriverError('INVALID_INPUT', 'terminate_app requires bundleId');
        cmd = ['xcrun', 'simctl', 'terminate', lease.nativeId, bundleId];
      } else {
        if (!action.artifactPath) throw new UiDriverError('INVALID_INPUT', 'install_app requires artifactPath for simctl install');
        cmd = ['xcrun', 'simctl', 'install', lease.nativeId, action.artifactPath];
      }
    } else {
      if (action.kind === 'install_app') {
        if (!action.artifactPath) throw new UiDriverError('INVALID_INPUT', 'install_app requires artifactPath (.apk)');
        cmd = [this.opts.adbPath ?? 'adb', '-s', lease.nativeId, 'install', '-r', action.artifactPath];
      } else {
        const pkg = action.bundleId ?? action.applicationId ?? action.appId;
        if (!pkg) throw new UiDriverError('INVALID_INPUT', 'app id required');
        if (action.kind === 'terminate_app') cmd = [this.opts.adbPath ?? 'adb', '-s', lease.nativeId, 'shell', 'am', 'force-stop', pkg];
        else cmd = [this.opts.adbPath ?? 'adb', '-s', lease.nativeId, 'shell', 'monkey', '-p', pkg, '-c', 'android.intent.category.LAUNCHER', '1'];
      }
    }

    const r = await this.run(cmd, { timeoutMs: 30_000 });
    // Re-baseline sim-use crash detector after intentional lifecycle change via simctl/adb.
    await this.run(['sim-use', 'app-state', '--reset', '--device', lease.nativeId], { timeoutMs: 10_000 });
    if (action.kind === 'launch_app') this.tracker.clearCrashBaseline(lease.nativeId);

    return baseResult(r.exitCode === 0 ? 'confirmed' : 'result_unknown', {
      ok: r.exitCode === 0,
      summary: `${action.kind} ${lease.platform} exit=${r.exitCode}`,
      ...(r.exitCode !== 0 ? { hint: (r.stderr || r.stdout).slice(0, 500) } : {}),
    });
  }

  private async actWait(lease: DeviceLease, action: Extract<UiAction, { kind: 'wait' }>, _opts: ActOptions): Promise<UiActionResult> {
    const timeoutMs = action.timeoutMs ?? 10_000;
    const deadline = this.now() + timeoutMs;
    let lastDetail = '';
    while (true) {
      try {
        const obs = await this.observe(lease, { timeoutMs: Math.min(5000, Math.max(1000, timeoutMs)) });
        lastDetail = obs.outline.slice(0, 400);
        const needle = action.label ?? action.text;
        const found = needle ? obs.outline.includes(needle) : true;
        const ok = action.absent ? !found : found;
        if (ok) {
          return UiActionResultSchema.parse({ verdict: 'confirmed', ok: true, changed: true, crashDetected: false, summary: 'wait condition satisfied via ui observation' });
        }
      } catch (e) {
        lastDetail = e instanceof Error ? e.message : String(e);
      }
      if (this.now() >= deadline) break;
      await this.sleep(Math.min(250, Math.max(10, Math.floor(timeoutMs / 10))));
    }
    return UiActionResultSchema.parse({
      verdict: 'not_settled',
      ok: false,
      changed: false,
      crashDetected: false,
      summary: `wait timed out after ${timeoutMs}ms (sim-use ui polling deadline reached)`,
      hint: lastDetail,
    });
  }

  async capture(lease: DeviceLease, kind: UiCaptureKind, opts: { timeoutMs?: number } = {}): Promise<UiCaptureResult> {
    assertLeaseValid(lease, { now: this.now() });
    const tmpDir = this.opts.tmpDir ?? os.tmpdir();
    fs.mkdirSync(tmpDir, { recursive: true, mode: 0o700 });
    const dev = lease.nativeId;

    if (kind === 'screenshot') {
      const out = path.join(tmpDir, `wb-su-shot-${crypto.randomUUID()}.png`);
      const r = await this.run(['sim-use', 'screenshot', '--output', out, '--device', dev], { timeoutMs: opts.timeoutMs ?? 15_000 });
      if (r.exitCode !== 0 || !fs.existsSync(out)) {
        throw new UiDriverError('SIM_USE_SCREENSHOT_FAILED', `sim-use screenshot failed: ${(r.stderr || r.stdout).slice(0, 300)}`);
      }
      return this.fileArtifact(out, 'screenshot', 'image/png');
    }

    if (kind === 'video_start') {
      if (this.recordings.has(dev)) throw new UiDriverError('VIDEO_ALREADY_RUNNING', `video recording already running for ${dev}`);
      const out = path.join(tmpDir, `wb-su-rec-${crypto.randomUUID()}.mp4`);
      const argv = ['sim-use', 'record-video', '--output', out, '--device', dev];
      const realArgv = this.opts.bin && this.opts.bin !== 'sim-use' ? [this.opts.bin, ...argv.slice(1)] : argv;
      const child = this.opts.spawnImpl
        ? this.opts.spawnImpl(realArgv)
        : spawn(realArgv[0], realArgv.slice(1), { stdio: ['ignore', 'pipe', 'pipe'], shell: false });
      child.stdout?.on('data', () => {});
      let stderrTail = '';
      child.stderr?.on('data', (c) => { stderrTail = (stderrTail + String(c)).slice(-2000); });
      const exited = new Promise<void>((resolve) => {
        child.once('exit', () => resolve());
        child.once('close', () => resolve());
        child.once('error', () => resolve());
      });
      const pid = child.pid ?? -1;
      this.recordings.set(dev, { child, pid, path: out, exited, stderrTail });
      return {
        sha256: crypto.createHash('sha256').update('su-video-start:' + out).digest('hex'),
        sizeBytes: 0,
        mediaType: 'video/mp4',
        kind: 'video_start',
        preview: out,
      };
    }

    if (kind === 'video_stop') {
      const rec = this.recordings.get(dev);
      if (!rec) throw new UiDriverError('NO_ACTIVE_RECORDING', `no sim-use recording in progress for ${dev}`);
      this.recordings.delete(dev);

      // Signal ONLY the exact recording PID with SIGTERM and never SIGKILL; wait for container finalization.
      const timeoutMs = opts.timeoutMs ?? 15_000;
      if (this.opts.killFn) {
        if (rec.pid > 0) this.opts.killFn(rec.pid, 'SIGTERM');
      } else if (rec.child.exitCode === null) {
        rec.child.kill('SIGTERM');
      }
      const timer = new Promise<'timeout'>((resolve) => {
        const t = setTimeout(() => resolve('timeout'), timeoutMs);
        t.unref?.();
      });
      const outcome = await Promise.race([rec.exited.then(() => 'exited' as const), timer]);
      if (outcome === 'timeout') {
        throw new UiDriverError('VIDEO_STOP_TIMEOUT', `sim-use record-video did not finalize within ${timeoutMs}ms after SIGTERM (not SIGKILLed)`, { status: 'inconclusive', signalsSent: ['SIGTERM'] });
      }
      if (!fs.existsSync(rec.path)) fs.writeFileSync(rec.path, '', { mode: 0o600 });
      return this.fileArtifact(rec.path, 'video_stop', 'video/mp4');
    }

    if (kind === 'logs') {
      const argv = lease.platform === 'android'
        ? ['adb', '-s', dev, 'logcat', '-d', '-t', '500']
        : ['xcrun', 'simctl', 'spawn', dev, 'log', 'show', '--last', '2m', '--style', 'compact'];
      const r = await this.run(argv, { timeoutMs: opts.timeoutMs ?? 10_000 });
      const out = path.join(tmpDir, `wb-su-logs-${crypto.randomUUID()}.txt`);
      fs.writeFileSync(out, r.stdout || r.stderr, { mode: 0o600 });
      return this.fileArtifact(out, 'logs', 'text/plain');
    }

    throw new UiDriverError('INVALID_INPUT', `unsupported capture kind ${kind as string}`);
  }

  private fileArtifact(p: string, kind: string, mediaType: string): UiCaptureResult {
    const data = fs.readFileSync(p);
    return {
      sha256: crypto.createHash('sha256').update(data).digest('hex'),
      sizeBytes: data.length,
      mediaType,
      kind,
      preview: p.slice(0, 4096),
    };
  }
}

function swipeCoordsForSimUse(action: { direction?: 'up' | 'down' | 'left' | 'right' | undefined; startX?: number | undefined; startY?: number | undefined; endX?: number | undefined; endY?: number | undefined }, sp?: { width: number; height: number }): { sx: number; sy: number; ex: number; ey: number } {
  if (action.startX !== undefined && action.startY !== undefined && action.endX !== undefined && action.endY !== undefined) {
    return { sx: action.startX, sy: action.startY, ex: action.endX, ey: action.endY };
  }
  const w = sp?.width ?? 390;
  const h = sp?.height ?? 844;
  const cx = Math.round(w / 2);
  const cy = Math.round(h / 2);
  switch (action.direction ?? 'up') {
    case 'up': return { sx: cx, sy: Math.round(h * 0.75), ex: cx, ey: Math.round(h * 0.25) };
    case 'down': return { sx: cx, sy: Math.round(h * 0.25), ex: cx, ey: Math.round(h * 0.75) };
    case 'left': return { sx: Math.round(w * 0.75), sy: cy, ex: Math.round(w * 0.25), ey: cy };
    case 'right': return { sx: Math.round(w * 0.25), sy: cy, ex: Math.round(w * 0.75), ey: cy };
  }
}
