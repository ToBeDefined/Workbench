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
  DeviceCapabilities,
  DeviceCondition,
} from '@wb/contracts/devices';
import { assertLeaseValid } from './capability-guard.js';
import { assertActionSupported } from './capability-guard.js';
import type { DriverExecFn, DriverExecResult } from './types.js';
import { UiDriverError } from './types.js';
import { MAX_OUTLINE_BYTES_DEFAULT } from './normalize.js';
import {
  buildBaguetteObserveArgv,
  parseBaguetteDescribeUi,
  mapActionToBaguetteCli,
  mapActionToBaguetteWire,
  mapBaguetteResultToActionResult,
  swipeCoords,
} from './baguette-map.js';
import { BaguetteSessionPool } from './baguette-session.js';

export interface BaguetteDriverOptions {
  exec?: DriverExecFn;
  baguetteBin?: string;
  tmpDir?: string;
  spawnImpl?: (argv: string[]) => ChildProcess;
  sessionPool?: BaguetteSessionPool;
  useSessionForGestures?: boolean;
  getCapabilities?: (lease: DeviceLease) => DeviceCapabilities | undefined;
  now?: () => number;
}

interface ActiveVideo {
  child: ChildProcess;
  path: string;
  exited: Promise<void>;
}

function defaultExec(baguetteBin: string): DriverExecFn {
  return (argv, opts) =>
    new Promise<DriverExecResult>((resolve) => {
      const realArgv = baguetteBin !== 'baguette' && argv[0] === 'baguette' ? [baguetteBin, ...argv.slice(1)] : argv;
      execFile(realArgv[0], realArgv.slice(1), {
        timeout: opts?.timeoutMs ?? 20_000,
        maxBuffer: 32 * 1024 * 1024,
        shell: false,
        windowsHide: true,
      }, (err, stdout, stderr) => {
        const e = err as (Error & { code?: unknown; killed?: boolean }) | null;
        resolve({
          exitCode: !err ? 0 : typeof e?.code === 'number' ? e.code : -1,
          stdout: String(stdout ?? (e as { stdout?: string } | null)?.stdout ?? ''),
          stderr: String(stderr ?? (e as { stderr?: string } | null)?.stderr ?? (err ? err.message : '')),
          timedOut: Boolean(e?.killed),
        });
      });
    });
}

function sha256FileSync(p: string): string {
  return crypto.createHash('sha256').update(fs.readFileSync(p)).digest('hex');
}

function artifactRefFromFile(p: string, kind: string, mediaType: string): UiCaptureResult {
  const st = fs.statSync(p);
  return {
    sha256: sha256FileSync(p),
    sizeBytes: st.size,
    mediaType,
    kind,
    preview: p.slice(0, 4096),
  };
}

export class BaguetteDriver implements UiDriver {
  readonly kind: UiDriverKind = 'baguette';
  private readonly opts: BaguetteDriverOptions;
  private readonly execFn: DriverExecFn;
  private readonly sessionPool: BaguetteSessionPool;
  private readonly useSessionForGestures: boolean;
  private readonly screenPointsByUdid = new Map<string, { width: number; height: number }>();
  private readonly armedConditions = new Map<string, Set<string>>();
  private readonly videos = new Map<string, ActiveVideo>();

  constructor(opts: BaguetteDriverOptions = {}) {
    this.opts = opts;
    this.execFn = opts.exec ?? defaultExec(opts.baguetteBin ?? 'baguette');
    this.sessionPool = opts.sessionPool ?? new BaguetteSessionPool({ bin: opts.baguetteBin ?? 'baguette', ...(opts.spawnImpl ? { spawnImpl: opts.spawnImpl } : {}) });
    this.useSessionForGestures = opts.useSessionForGestures ?? true;
  }

  supports(target: DeviceTarget): boolean {
    return target.platform === 'ios';
  }

  private now(): number {
    return this.opts.now ? this.opts.now() : Date.now();
  }

  private screenPoints(udid: string): { width: number; height: number } | undefined {
    return this.screenPointsByUdid.get(udid);
  }

  private cacheObservation(lease: DeviceLease, obs?: UiObservation): void {
    if (obs?.screenPoints) this.screenPointsByUdid.set(lease.nativeId, { width: obs.screenPoints.width, height: obs.screenPoints.height });
  }

  private async run(argv: string[], opts?: { timeoutMs?: number }): Promise<DriverExecResult> {
    const realArgv = this.opts.baguetteBin && this.opts.baguetteBin !== 'baguette' && argv[0] === 'baguette'
      ? [this.opts.baguetteBin, ...argv.slice(1)]
      : argv;
    return this.execFn(realArgv, opts);
  }

  onLeaseReleased(lease: DeviceLease): void {
    this.releaseLease(lease);
  }

  releaseLease(lease: DeviceLease): void {
    this.sessionPool.releaseDevice(lease.nativeId);
    this.screenPointsByUdid.delete(lease.nativeId);
    this.armedConditions.delete(lease.nativeId);
  }

  close(): void {
    this.sessionPool.closeAll();
  }

  async observe(lease: DeviceLease, opts: ObserveOptions = {}): Promise<UiObservation> {
    assertLeaseValid(lease, { now: this.now() });
    const timeoutMs = opts.timeoutMs ?? 15_000;
    const r = await this.run(buildBaguetteObserveArgv(lease.nativeId, true), { timeoutMs });
    if (r.exitCode !== 0) {
      throw new UiDriverError('DESCRIBE_UI_FAILED', `baguette describe-ui --short failed (exit ${r.exitCode}): ${(r.stderr || r.stdout).slice(0, 500)}`);
    }
    let obs: UiObservation;
    try {
      obs = parseBaguetteDescribeUi(r.stdout, { maxOutlineBytes: opts.maxOutlineBytes ?? MAX_OUTLINE_BYTES_DEFAULT });
    } catch (e) {
      throw new UiDriverError('DESCRIBE_UI_FAILED', `failed to parse baguette describe-ui output: ${e instanceof Error ? e.message : String(e)}`);
    }

    // --short may omit outer `screen`: fetch full describe-ui once when screenPoints not yet known.
    if (!obs.screenPoints && !this.screenPoints(lease.nativeId)) {
      const full = await this.run(buildBaguetteObserveArgv(lease.nativeId, false), { timeoutMs });
      if (full.exitCode === 0) {
        try {
          const fullObs = parseBaguetteDescribeUi(full.stdout, { maxOutlineBytes: opts.maxOutlineBytes ?? MAX_OUTLINE_BYTES_DEFAULT });
          if (fullObs.screenPoints) obs = { ...obs, screenPoints: fullObs.screenPoints };
        } catch { /* keep short obs */ }
      }
    }
    if (!obs.screenPoints && this.screenPoints(lease.nativeId)) {
      obs = { ...obs, screenPoints: this.screenPoints(lease.nativeId) };
    }
    this.cacheObservation(lease, obs);
    return obs;
  }

  async act(lease: DeviceLease, actionInput: UiAction, opts: ActOptions = {}): Promise<UiActionResult> {
    const t0 = this.now();
    assertLeaseValid(lease, { now: t0 });
    const action = UiActionSchema.parse(actionInput);
    if (this.opts.getCapabilities) {
      const caps = this.opts.getCapabilities(lease);
      if (caps) assertActionSupported(caps, action);
    }

    if (action.kind === 'wait') return this.actWait(lease, action, opts);

    if (this.useSessionForGestures && (action.kind === 'tap' || action.kind === 'swipe' || action.kind === 'scroll')) {
      const effectiveAction: UiAction = action.kind === 'scroll' ? { kind: 'swipe', direction: action.direction } : action;
      const env = mapActionToBaguetteWire(effectiveAction, {
        nativeId: lease.nativeId,
        screenPoints: this.screenPoints(lease.nativeId),
      });
      const raw = await this.sessionPool.send(lease.nativeId, env);
      const mapped = mapBaguetteResultToActionResult(raw, {
        action: effectiveAction,
        verb: effectiveAction.kind === 'tap' ? 'tap' : 'swipe',
        durationMs: Math.max(0, this.now() - t0),
      });
      this.cacheObservation(lease, mapped.observation);
      return mapped;
    }

    const plan = mapActionToBaguetteCli(action, {
      nativeId: lease.nativeId,
      screenPoints: this.screenPoints(lease.nativeId),
    });
    const r = await this.run(plan.argv, { timeoutMs: opts.timeoutMs ?? 20_000 });
    let rawObj: Record<string, unknown>;
    try {
      rawObj = r.stdout.trim().startsWith('{') ? (JSON.parse(r.stdout) as Record<string, unknown>) : { ok: r.exitCode === 0 };
    } catch {
      rawObj = { ok: r.exitCode === 0 };
    }
    if (r.exitCode !== 0 && rawObj.ok !== false) {
      rawObj = { ok: false, error: (r.stderr || r.stdout || `exit ${r.exitCode}`).slice(0, 1000) };
    }

    let readbackConfirmed: boolean | undefined;
    if (plan.needsTextReadback && r.exitCode === 0) {
      if (plan.verb === 'fill' && rawObj.ok !== false) {
        readbackConfirmed = true;
      } else if (action.kind === 'type_text') {
        try {
          const obs = await this.observe(lease);
          const text = action.text;
          readbackConfirmed = obs.outline.includes(text) || obs.affordances.some((a) => a.value === text || a.label === text);
        } catch {
          readbackConfirmed = false;
        }
      }
    }

    const mapped = mapBaguetteResultToActionResult(rawObj, {
      action,
      verb: plan.verb,
      durationMs: Math.max(0, this.now() - t0),
      ...(readbackConfirmed !== undefined ? { readbackConfirmed, needReadback: plan.needsTextReadback } : {}),
    });
    this.cacheObservation(lease, mapped.observation);
    return mapped;
  }

  private async actWait(lease: DeviceLease, action: Extract<UiAction, { kind: 'wait' }>, opts: ActOptions): Promise<UiActionResult> {
    const timeoutMs = action.timeoutMs ?? opts.timeoutMs ?? 10_000;
    const deadline = this.now() + timeoutMs;
    let matched = false;
    let lastOutline = '';
    while (this.now() <= deadline) {
      try {
        const obs = await this.observe(lease, { timeoutMs: 5000 });
        lastOutline = obs.outline;
        const needle = action.label ?? action.text;
        const found = needle ? obs.outline.includes(needle) || obs.affordances.some((a) => a.label === needle || a.label.includes(needle)) : true;
        matched = action.absent ? !found : found;
        if (matched) break;
      } catch {
        // Keep bounded polling until deadline.
      }
      if (this.now() >= deadline) break;
      await new Promise((r) => setTimeout(r, 100));
    }
    return UiActionResultSchema.parse({
      verdict: matched ? 'confirmed' : 'not_settled',
      ok: matched,
      changed: matched,
      summary: (matched ? 'wait condition satisfied' : `wait condition not met within ${timeoutMs}ms`).slice(0, 2000),
      ...(matched ? {} : { hint: lastOutline.slice(0, 500) }),
      crashDetected: false,
      durationMs: timeoutMs,
    });
  }

  async capture(lease: DeviceLease, kind: UiCaptureKind, opts: { timeoutMs?: number } = {}): Promise<UiCaptureResult> {
    assertLeaseValid(lease, { now: this.now() });
    const tmpDir = this.opts.tmpDir ?? os.tmpdir();
    fs.mkdirSync(tmpDir, { recursive: true, mode: 0o700 });
    const udid = lease.nativeId;
    const timeoutMs = opts.timeoutMs ?? 10_000;

    if (kind === 'screenshot') {
      const out1 = path.join(tmpDir, `wb-shot-${crypto.randomUUID()}.png`);
      const r1 = await this.run(['baguette', 'screenshot', '--udid', udid, '--output', out1, '--format', 'png'], { timeoutMs });
      if (r1.exitCode === 0 && fs.existsSync(out1) && fs.statSync(out1).size > 0) {
        return artifactRefFromFile(out1, 'screenshot', 'image/png');
      }

      // One light scroll nudge then exactly one retry; second failure is inconclusive (never loop).
      const sp = this.screenPoints(udid) ?? { width: 390, height: 844 };
      const cx = Math.round(sp.width / 2);
      await this.run([
        'baguette', 'swipe', '--udid', udid,
        '--start-x', String(cx), '--start-y', String(Math.round(sp.height * 0.52)),
        '--end-x', String(cx), '--end-y', String(Math.round(sp.height * 0.47)),
        '--width', String(sp.width), '--height', String(sp.height),
      ], { timeoutMs: 5000 });

      const out2 = path.join(tmpDir, `wb-shot-${crypto.randomUUID()}.png`);
      const r2 = await this.run(['baguette', 'screenshot', '--udid', udid, '--output', out2, '--format', 'png'], { timeoutMs });
      if (r2.exitCode === 0 && fs.existsSync(out2) && fs.statSync(out2).size > 0) {
        return artifactRefFromFile(out2, 'screenshot', 'image/png');
      }
      throw new UiDriverError('SCREENSHOT_TIMEOUT_INCONCLUSIVE', 'screenshot timed out twice even after light nudge', { status: 'inconclusive', verdictHint: 'inconclusive' });
    }

    if (kind === 'logs') {
      const r = await this.run(['baguette', 'logs', '--udid', udid, '--style', 'compact'], { timeoutMs: opts.timeoutMs ?? 2000 });
      const out = path.join(tmpDir, `wb-logs-${crypto.randomUUID()}.log`);
      fs.writeFileSync(out, r.stdout || r.stderr, { mode: 0o600 });
      return artifactRefFromFile(out, 'logs', 'text/plain');
    }

    if (kind === 'video_start') {
      if (this.videos.has(udid)) throw new UiDriverError('VIDEO_ALREADY_RUNNING', `video recording already active for ${udid}`);
      const out = path.join(tmpDir, `wb-rec-${crypto.randomUUID()}.mp4`);
      const argv = this.opts.baguetteBin && this.opts.baguetteBin !== 'baguette'
        ? [this.opts.baguetteBin, 'record', '--udid', udid, '--output', out]
        : ['baguette', 'record', '--udid', udid, '--output', out];
      const child = this.opts.spawnImpl ? this.opts.spawnImpl(argv) : spawn(argv[0], argv.slice(1), { stdio: ['ignore', 'pipe', 'pipe'], shell: false });
      child.stdout?.on('data', () => {});
      child.stderr?.on('data', () => {});
      const exited = new Promise<void>((resolve) => {
        child.once('exit', () => resolve());
        child.once('close', () => resolve());
        child.once('error', () => resolve());
      });
      this.videos.set(udid, { child, path: out, exited });
      return {
        sha256: crypto.createHash('sha256').update('video-start:' + out).digest('hex'),
        sizeBytes: 0,
        mediaType: 'video/mp4',
        kind: 'video_start',
        preview: out,
      };
    }

    if (kind === 'video_stop') {
      const v = this.videos.get(udid);
      if (!v) throw new UiDriverError('NO_ACTIVE_RECORDING', `no active video recording for ${udid}`);
      this.videos.delete(udid);
      if (v.child.exitCode === null && !v.child.killed) {
        // Only SIGTERM to allow MP4 container finalization; never SIGKILL here.
        v.child.kill('SIGTERM');
      }
      const timeoutPromise = new Promise<'timeout'>((resolve) => {
        const t = setTimeout(() => resolve('timeout'), opts.timeoutMs ?? 10_000);
        t.unref?.();
      });
      const finished = await Promise.race([v.exited.then(() => 'exited' as const), timeoutPromise]);
      if (finished === 'timeout') {
        throw new UiDriverError('VIDEO_FINALIZE_TIMEOUT', 'video recorder did not finish containerization within timeout after SIGTERM', { status: 'inconclusive' });
      }
      if (!fs.existsSync(v.path)) fs.writeFileSync(v.path, '', { mode: 0o600 });
      return artifactRefFromFile(v.path, 'video_stop', 'video/mp4');
    }

    throw new UiDriverError('INVALID_INPUT', `unsupported capture kind ${kind as string}`);
  }

  async setCondition(lease: DeviceLease, condition: DeviceCondition, opts: { timeoutMs?: number } = {}): Promise<{ requiresRelaunch: boolean }> {
    assertLeaseValid(lease, { now: this.now() });
    const udid = lease.nativeId;
    const timeoutMs = opts.timeoutMs ?? 15_000;
    let armedSet = this.armedConditions.get(udid);
    if (!armedSet) { armedSet = new Set(); this.armedConditions.set(udid, armedSet); }

    const mustOk = async (argv: string[]) => {
      const r = await this.run(argv, { timeoutMs });
      if (r.exitCode !== 0) throw new UiDriverError('CONDITION_FAILED', `setCondition command failed (${condition.kind}): ${(r.stderr || r.stdout).slice(0, 300)}`);
    };

    switch (condition.kind) {
      case 'network': {
        const net = condition.network ?? String(condition.value ?? 'wifi');
        const flagArgs = net === 'offline' ? ['--offline'] : ['--profile', net.replace(/[^a-zA-Z0-9-]/g, '')];
        await mustOk(['baguette', 'network', 'set', '--udid', udid, ...flagArgs]);
        if (!armedSet.has('network')) {
          armedSet.add('network');
          return { requiresRelaunch: true };
        }
        return { requiresRelaunch: false };
      }
      case 'location': {
        const loc = condition.location;
        if (!loc) throw new UiDriverError('INVALID_INPUT', 'location condition requires location {latitude, longitude}');
        await mustOk(['baguette', 'location', 'set', '--udid', udid, `${loc.latitude},${loc.longitude}`]);
        return { requiresRelaunch: false };
      }
      case 'appearance': {
        const val = typeof condition.value === 'string' ? condition.value : 'dark';
        await mustOk(['baguette', 'interface', 'appearance', '--udid', udid, val]);
        return { requiresRelaunch: false };
      }
      case 'privacy': {
        const v = condition.value && typeof condition.value === 'object' ? (condition.value as Record<string, unknown>) : {};
        const bundleId = typeof v.bundleId === 'string' ? v.bundleId : '';
        const service = typeof v.service === 'string' ? v.service : '';
        const action = typeof v.action === 'string' ? v.action : 'grant';
        if (!bundleId || !service) throw new UiDriverError('INVALID_INPUT', 'privacy condition requires bundleId and service');
        await mustOk(['baguette', 'privacy', action, '--udid', udid, '--bundle-id', bundleId, '--service', service]);
        return { requiresRelaunch: true };
      }
      case 'defaults': {
        const d = condition.defaults;
        if (!d) throw new UiDriverError('INVALID_INPUT', 'defaults condition requires defaults {domain, key, value}');
        const type = typeof d.value === 'boolean' ? 'bool' : Number.isInteger(d.value) ? 'int' : typeof d.value === 'number' ? 'float' : 'string';
        await mustOk(['baguette', 'defaults', 'write', '--udid', udid, '--bundle-id', d.domain, '--key', d.key, '--type', type, '--value', String(d.value)]);
        return { requiresRelaunch: true };
      }
      case 'motion': {
        const act = String(condition.value ?? 'walking').replace(/[^a-zA-Z0-9-]/g, '');
        if (!armedSet.has('motion')) {
          await mustOk(['baguette', 'motion', 'start', '--udid', udid, '--activity', act]);
          armedSet.add('motion');
          return { requiresRelaunch: true };
        }
        await mustOk(['baguette', 'motion', 'set', '--udid', udid, '--activity', act]);
        return { requiresRelaunch: false };
      }
      case 'camera': {
        // Camera source arming has no baguette one-shot CLI (WS-only); relaunch required after arming.
        armedSet.add('camera');
        return { requiresRelaunch: true };
      }
      case 'status_bar': {
        const clear = condition.value === 'clear' || condition.value === null;
        await mustOk(clear ? ['baguette', 'status-bar', 'clear', '--udid', udid] : ['baguette', 'status-bar', 'override', '--udid', udid]);
        return { requiresRelaunch: false };
      }
      case 'locale': {
        await mustOk(['xcrun', 'simctl', 'spawn', udid, 'defaults', 'write', '-g', 'AppleLocale', String(condition.value ?? 'en_US')]);
        return { requiresRelaunch: true };
      }
      case 'push': {
        const v = condition.value as { bundleId?: string; filePath?: string } | undefined;
        if (!v?.bundleId || !v?.filePath) throw new UiDriverError('INVALID_INPUT', 'push condition requires {bundleId, filePath}');
        await mustOk(['baguette', 'notify', '--udid', udid, '--bundle-id', v.bundleId, '--file', v.filePath]);
        return { requiresRelaunch: false };
      }
      default:
        throw new UiDriverError('INVALID_INPUT', `unsupported condition kind`);
    }
  }
}

export { swipeCoords };
