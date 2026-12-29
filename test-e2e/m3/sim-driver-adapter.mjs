// Pure Node ESM driver adapter for M3 deterministic simulator E2E.
// Wraps real BaguetteDriver / SimUseDriver (injected as baseDriver) so:
//  - launch_app forwards explicit launch args (-InjectBug toggle_not_saved on iOS, --es injectBug ... on Android)
//    including MobileVerifier's initial launch_app which carries no args field.
//  - explicit tap.expect and wait assertions are decided from fresh observe() ground truth, and unreachable devices
//    are surfaced as R01 device-offline infrastructure errors rather than false product assertion failures.
import { execFile } from 'node:child_process';

export function defaultExecFn(argv, opts = {}) {
  return new Promise((resolve) => {
    execFile(argv[0], argv.slice(1), {
      encoding: 'utf8',
      timeout: opts.timeoutMs ?? 30_000,
      maxBuffer: 16 * 1024 * 1024,
      shell: false,
      windowsHide: true,
    }, (err, stdout, stderr) => {
      const e = err;
      resolve({
        exitCode: !err ? 0 : typeof e.code === 'number' ? e.code : -1,
        stdout: String(stdout ?? ''),
        stderr: String(stderr ?? (err ? err.message : '')),
      });
    });
  });
}

export function normalizeAndroidIntentExtras(rawArgs = []) {
  if (!Array.isArray(rawArgs) || rawArgs.length === 0) return [];
  if (rawArgs[0] && String(rawArgs[0]).startsWith('-')) {
    return rawArgs.map((x) => String(x));
  }
  if (rawArgs.length % 2 !== 0) {
    throw new Error(`Android launch args must be --es key value flags or key/value pairs; got odd pair list: ${JSON.stringify(rawArgs)}`);
  }
  const out = [];
  for (let i = 0; i < rawArgs.length; i += 2) {
    out.push('--es', String(rawArgs[i]), String(rawArgs[i + 1]));
  }
  return out;
}

export function buildLaunchCommand({ platform, nativeId, action, defaultLaunchArgs = [], adbPath = 'adb', launchActivity }) {
  const effectiveArgs = Array.isArray(action.args) && action.args.length > 0 ? action.args : defaultLaunchArgs;
  if (platform === 'ios') {
    const bundleId = action.bundleId ?? action.appId ?? action.applicationId;
    if (!bundleId) throw new Error('iOS launch_app requires bundleId/appId');
    const argv = [
      'xcrun', 'simctl', 'launch',
      ...(action.restart !== false ? ['--terminate-running-process'] : []),
      nativeId, bundleId,
      ...effectiveArgs.map(String),
    ];
    return { preTerminateArgv: null, argv };
  }

  const pkg = action.applicationId ?? action.bundleId ?? action.appId;
  if (!pkg) throw new Error('Android launch_app requires applicationId/bundleId');
  const activity = launchActivity ?? `${pkg}/.MainActivity`;
  const extras = normalizeAndroidIntentExtras(effectiveArgs);
  const preTerminateArgv = action.restart !== false ? [adbPath, '-s', nativeId, 'shell', 'am', 'force-stop', pkg] : null;
  const argv = [adbPath, '-s', nativeId, 'shell', 'am', 'start', '-W', '-n', activity, ...extras];
  return { preTerminateArgv, argv };
}

function outlineHas(obs, needle) {
  if (!needle) return true;
  const outline = typeof obs?.outline === 'string' ? obs.outline : '';
  if (outline.includes(needle)) return true;
  if (Array.isArray(obs?.affordances)) {
    return obs.affordances.some((a) => typeof a?.label === 'string' && (a.label === needle || a.label.includes(needle)));
  }
  return false;
}

export function createE2EDriverAdapter({
  baseDriver,
  platform,
  defaultLaunchArgs = [],
  launchActivity,
  adbPath = 'adb',
  execFn = defaultExecFn,
  isDeviceReachable,
} = {}) {
  if (!baseDriver || typeof baseDriver.act !== 'function' || typeof baseDriver.observe !== 'function') {
    throw new Error('createE2EDriverAdapter requires baseDriver with act and observe');
  }

  const reachable = async (lease) => {
    if (typeof isDeviceReachable === 'function') {
      try { return Boolean(await isDeviceReachable(lease)); } catch { return false; }
    }
    try {
      await baseDriver.observe(lease, { includeScreenshot: false });
      return true;
    } catch {
      return false;
    }
  };

  const offlineError = (lease) =>
    new Error(`device offline: simulator/emulator ${lease.nativeId} is offline or disconnected (reachability probe failed)`);

  return {
    kind: baseDriver.kind,
    supports(target) {
      return typeof baseDriver.supports === 'function' ? baseDriver.supports(target) : true;
    },
    observe(lease, opts) {
      return baseDriver.observe(lease, opts);
    },
    capture(lease, kind, opts) {
      return baseDriver.capture(lease, kind, opts);
    },
    setCondition(lease, condition, opts) {
      if (typeof baseDriver.setCondition === 'function') return baseDriver.setCondition(lease, condition, opts);
      return Promise.resolve({ requiresRelaunch: false });
    },

    async act(lease, action, opts = {}) {
      if (action.kind === 'launch_app') {
        const t0 = Date.now();
        const cmd = buildLaunchCommand({
          platform: lease.platform ?? platform,
          nativeId: lease.nativeId,
          action,
          defaultLaunchArgs,
          adbPath,
          ...(launchActivity !== undefined ? { launchActivity } : {}),
        });
        if (cmd.preTerminateArgv) {
          await execFn(cmd.preTerminateArgv, { timeoutMs: 20_000 });
        }
        const r = await execFn(cmd.argv, { timeoutMs: action.timeoutMs ?? opts.timeoutMs ?? 30_000 });
        if (r.exitCode !== 0) {
          if (!(await reachable(lease))) throw offlineError(lease);
          return {
            verdict: 'result_unknown',
            ok: false,
            changed: false,
            crashDetected: false,
            summary: `launch_app command failed on reachable device: exit=${r.exitCode} ${String(r.stderr || r.stdout).slice(0, 400)}`,
            durationMs: Math.max(0, Date.now() - t0),
          };
        }
        // Best-effort observation refresh; scenario-exec falls back to its own observe if omitted.
        let observation;
        try { observation = await baseDriver.observe(lease, { includeScreenshot: false }); } catch { observation = undefined; }
        return {
          verdict: 'confirmed',
          ok: true,
          changed: true,
          crashDetected: false,
          summary: `launch_app confirmed (explicit simctl/am start with configured launch args)`,
          ...(observation !== undefined ? { observation } : {}),
          durationMs: Math.max(0, Date.now() - t0),
        };
      }

      if (action.kind === 'tap' && (action.expect || action.expectGone)) {
        const t0 = Date.now();
        const baseAction = { ...action };
        // Base driver performs the physical tap; expectation is verified by our fresh observation below.
        delete baseAction.expect;
        delete baseAction.expectGone;
        const baseRes = await baseDriver.act(lease, baseAction, { timeoutMs: opts.timeoutMs ?? 20_000 });
        if (baseRes && (baseRes.verdict === 'crash_detected' || baseRes.crashDetected)) return baseRes;
        const obs = await baseDriver.observe(lease, { includeScreenshot: false });
        const ok = outlineHas(obs, action.expect) && (!action.expectGone || !outlineHas(obs, action.expectGone));
        return {
          verdict: ok ? 'confirmed' : 'sent_no_change',
          ok,
          changed: ok,
          crashDetected: false,
          summary: ok
            ? `tap expectation confirmed: ${action.expect ?? ''} ${action.expectGone ? 'gone ' + action.expectGone : ''}`.trim()
            : `tap expectation NOT met while device reachable: expected=${action.expect ?? '-'} expectGone=${action.expectGone ?? '-'}`,
          ...(obs !== undefined ? { observation: obs } : {}),
          durationMs: Math.max(0, Date.now() - t0),
        };
      }

      const res = await baseDriver.act(lease, action, opts);
      if (action.kind === 'wait' && (action.label || action.text)) {
        if (res && (res.verdict === 'confirmed' || res.ok === true)) return res;
        if (res && (res.verdict === 'crash_detected' || res.crashDetected)) return res;
        // Distinguish "device died during wait" from "UI assertion unmet".
        if (!(await reachable(lease))) throw offlineError(lease);
        return {
          ...res,
          verdict: 'sent_no_change',
          ok: false,
          changed: false,
          summary: `explicit wait assertion unmet on reachable device: ${res?.summary ?? ''}`.trim(),
        };
      }
      return res;
    },
  };
}

export function buildFiveStepPersistenceScenario({ id = 'toggle_persist_5step', platform = 'ios', name } = {}) {
  const appRef = platform === 'ios' ? { bundleId: 'com.example.wbtoy' } : { applicationId: 'com.example.wbtoy' };
  return {
    id,
    name: name ?? 'Toggle persistence across cold restart (5 steps)',
    successCriteria: [
      'Tapping toggle_persist turns status label to STATUS_ON',
      'After cold app restart toggle_persist remains persisted and status shows STATUS_ON',
    ],
    steps: [
      { kind: 'launch_app', ...appRef, restart: true, timeoutMs: 30_000 },
      { kind: 'tap', label: 'toggle_persist', expect: 'STATUS_ON', timeoutMs: 10_000 },
      { kind: 'wait', text: 'STATUS_ON', timeoutMs: 8_000 },
      { kind: 'launch_app', ...appRef, restart: true, timeoutMs: 30_000 },
      { kind: 'wait', text: 'STATUS_ON', timeoutMs: 8_000 },
    ],
    timeoutMs: 120_000,
    maxUiSteps: 10,
  };
}

export function buildInfraProbeScenario({ id = 'infra_probe_short_wait', platform = 'ios' } = {}) {
  const appRef = platform === 'ios' ? { bundleId: 'com.example.wbtoy' } : { applicationId: 'com.example.wbtoy' };
  return {
    id,
    name: 'Infra probe on shut-down device',
    successCriteria: ['App launches and reaches STATUS_OFF on healthy device'],
    steps: [
      { kind: 'launch_app', ...appRef, restart: true, timeoutMs: 10_000 },
      { kind: 'wait', text: 'STATUS_OFF', timeoutMs: 2_000 },
    ],
    timeoutMs: 30_000,
    maxUiSteps: 5,
  };
}
