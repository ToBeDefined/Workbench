#!/usr/bin/env node
/**
 * Spike M0-MOB-01: verify baguette describe-ui / tap / persistent `input` under non-interactive
 * Node child_process.spawn (and optionally launchd gui/<uid>) without EVER touching pre-existing simulators.
 *
 * Modes:
 *   (default) / --dry-run   Print plan and safety invariants. Spawns nothing. Exit 0.
 *   --self-test             Offline U0 safety guard & cleanup tests using in-memory fake simctl/baguette. Exit 0 on pass.
 *   --execute               Real simulator flow. Hard-refuses (exit 2, zero side effects) unless WB_RUN_SIM_TESTS=1.
 *   --test-launchd          With --execute and WB_RUN_SIM_TESTS=1: also run the probe inside a temporary gui/<uid> LaunchAgent.
 *   --launchd-child <file>  Internal: invoked by the temporary LaunchAgent plist, writes JSON report to <file>.
 */
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import { spawn, spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const SCRIPT_PATH = fileURLToPath(import.meta.url);
const SIM_ENV = 'WB_RUN_SIM_TESTS';
const PREFIX = 'WB-Spike-';
const SETTINGS_BUNDLE = 'com.apple.Preferences';

export class SimSafetyError extends Error {
  constructor(reasonCode, message) {
    super(message);
    this.name = 'SimSafetyError';
    this.reasonCode = reasonCode;
    this.exitCode = 3;
  }
}

export class EnvGuardError extends Error {
  constructor(message) {
    super(message);
    this.name = 'EnvGuardError';
    this.exitCode = 2;
  }
}

export function assertSimEnvAllowed(env) {
  if (env[SIM_ENV] !== '1') {
    throw new EnvGuardError(`Refusing simulator execution: ${SIM_ENV}=1 is required. Default is --dry-run; zero simctl/baguette commands were run.`);
  }
}

// ---------------------------------------------------------------------------
// CLI argv helpers (always array argv, never shell strings)
// ---------------------------------------------------------------------------

export const CMD = {
  simctl: 'xcrun',
  baguette: 'baguette',
  launchctl: '/bin/launchctl',
};

export function simctlArgv(args) {
  return [CMD.simctl, ['simctl', ...args]];
}

export function baguetteArgv(args) {
  return [CMD.baguette, args];
}

// ---------------------------------------------------------------------------
// Real child_process ports (non-interactive spawn, stdio pipes, never TTY)
// ---------------------------------------------------------------------------

export function createNodePorts() {
  async function exec(cmd, args, opts = {}) {
    const timeoutMs = opts.timeoutMs ?? 60_000;
    const started = performance.now();
    return new Promise((resolve, reject) => {
      const child = spawn(cmd, args, {
        cwd: opts.cwd,
        env: opts.env || cleanSubprocessEnv(),
        stdio: ['pipe', 'pipe', 'pipe'],
        shell: false,
        detached: true,
      });
      let stdout = '';
      let stderr = '';
      let settled = false;
      const timer = setTimeout(() => {
        if (settled) return;
        try { process.kill(-child.pid, 'SIGKILL'); } catch {}
        child.kill('SIGKILL');
        settled = true;
        reject(new Error(`Command timed out after ${timeoutMs}ms: ${cmd} ${args.join(' ')}`));
      }, timeoutMs);

      child.stdout.on('data', (d) => { stdout += d.toString('utf8'); });
      child.stderr.on('data', (d) => { stderr += d.toString('utf8'); });
      child.on('error', (err) => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        reject(err);
      });
      child.on('close', (code, signal) => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        resolve({ code: code ?? (signal ? 1 : 0), signal, stdout, stderr, durationMs: performance.now() - started });
      });
      if (opts.stdinData !== undefined) child.stdin.write(opts.stdinData);
      child.stdin.end();
    });
  }

  function spawnPersistent(cmd, args, opts = {}) {
    const started = performance.now();
    const child = spawn(cmd, args, {
      env: opts.env || cleanSubprocessEnv(),
      stdio: ['pipe', 'pipe', 'pipe'],
      shell: false,
      detached: true,
    });
    let lineBuf = '';
    let stderr = '';
    const pending = [];
    const lineQueue = [];
    child.stdout.on('data', (d) => {
      lineBuf += d.toString('utf8');
      let i;
      while ((i = lineBuf.indexOf('\n')) >= 0) {
        const line = lineBuf.slice(0, i);
        lineBuf = lineBuf.slice(i + 1);
        if (!line.trim()) continue;
        let parsed = null;
        try { parsed = JSON.parse(line); } catch { parsed = { nonJson: line }; }
        if (pending.length) pending.shift()(parsed);
        else lineQueue.push(parsed);
      }
    });
    child.stderr.on('data', (d) => { stderr += d.toString('utf8'); });
    let exited = false;
    const exitPromise = new Promise((resolve) => child.on('close', (code, signal) => { exited = true; resolve({ code, signal }); }));

    return {
      pid: child.pid,
      spawnDurationMs: performance.now() - started,
      async request(obj, timeoutMs = 30_000) {
        const t0 = performance.now();
        const replyPromise = lineQueue.length
          ? Promise.resolve(lineQueue.shift())
          : new Promise((resolve, reject) => {
            const timer = setTimeout(() => {
              const idx = pending.indexOf(deliver);
              if (idx >= 0) pending.splice(idx, 1);
              reject(new Error(`baguette input reply timeout after ${timeoutMs}ms`));
            }, timeoutMs);
            const deliver = (val) => { clearTimeout(timer); resolve(val); };
            pending.push(deliver);
          });
        child.stdin.write(JSON.stringify(obj) + '\n');
        const reply = await replyPromise;
        return { reply, rttMs: performance.now() - t0 };
      },
      async close() {
        if (!exited) {
          try { child.stdin.end(); } catch {}
          await Promise.race([exitPromise, new Promise((r) => setTimeout(r, 2000))]);
        }
        if (!exited) {
          try { process.kill(-child.pid, 'SIGTERM'); } catch {}
          try { child.kill('SIGTERM'); } catch {}
          await Promise.race([exitPromise, new Promise((r) => setTimeout(r, 1000))]);
        }
        if (!exited) {
          try { process.kill(-child.pid, 'SIGKILL'); } catch {}
          try { child.kill('SIGKILL'); } catch {}
        }
      },
      stderrTail() {
        return stderr.slice(-2000);
      },
    };
  }

  return { exec, spawnPersistent, now: () => Date.now() };
}

function cleanSubprocessEnv() {
  const env = {
    PATH: process.env.PATH || '/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin',
    HOME: os.homedir(),
    TMPDIR: os.tmpdir(),
    LANG: 'en_US.UTF-8',
    LC_ALL: 'en_US.UTF-8',
    DEVELOPER_DIR: process.env.DEVELOPER_DIR || undefined,
  };
  if (!env.DEVELOPER_DIR) delete env.DEVELOPER_DIR;
  return env;
}

// ---------------------------------------------------------------------------
// Parsing helpers
// ---------------------------------------------------------------------------

function extractSimDevices(listJson) {
  const out = new Map();
  const buckets = listJson?.devices;
  if (buckets && typeof buckets === 'object' && !Array.isArray(buckets)) {
    for (const [runtime, arr] of Object.entries(buckets)) {
      if (!Array.isArray(arr)) continue;
      for (const d of arr) {
        if (d && typeof d.udid === 'string') {
          out.set(d.udid, { udid: d.udid, name: String(d.name || ''), state: String(d.state || ''), runtime });
        }
      }
    }
  }
  return out;
}

function extractBaguetteUdids(bagList) {
  const udids = new Set();
  const visit = (node) => {
    if (Array.isArray(node)) {
      for (const item of node) {
        if (typeof item === 'string') udids.add(item);
        else if (item && typeof item === 'object') {
          const u = item.udid || item.identifier || item.id;
          if (typeof u === 'string') udids.add(u);
        }
      }
    } else if (node && typeof node === 'object') {
      for (const key of ['running', 'available', 'devices', 'simulators']) {
        if (key in node) visit(node[key]);
      }
      if (node.devices && typeof node.devices === 'object' && !Array.isArray(node.devices)) {
        for (const arr of Object.values(node.devices)) visit(arr);
      }
    }
  };
  visit(bagList);
  return udids;
}

function tryParseJson(text) {
  const trimmed = (text || '').trim();
  if (!trimmed) return null;
  try { return JSON.parse(trimmed); } catch {}
  // Some CLIs log a line before JSON: try from first '{' or '['.
  const idx = Math.min(...['{', '['].map((c) => { const i = trimmed.indexOf(c); return i < 0 ? Infinity : i; }));
  if (Number.isFinite(idx)) {
    try { return JSON.parse(trimmed.slice(idx)); } catch {}
  }
  return null;
}

function collectAffordanceNames(desc) {
  const names = [];
  const list = desc?.affordances ?? desc?.ui?.affordances ?? [];
  if (Array.isArray(list)) {
    for (const item of list) {
      if (typeof item === 'string') names.push(item);
      else if (item && typeof item === 'object') {
        for (const key of ['name', 'label', 'title', 'identifier']) {
          if (typeof item[key] === 'string' && item[key]) { names.push(item[key]); break; }
        }
      }
    }
  }
  return [...new Set(names)];
}

function screenTextOf(desc) {
  if (!desc || typeof desc !== 'object') return '';
  if (Array.isArray(desc.text)) return desc.text.join(' ');
  if (typeof desc.text === 'string') return desc.text;
  return JSON.stringify({ affordances: desc.affordances, values: desc.values });
}

async function runChecked(ports, argv, opts, label, allowNonZero = false) {
  const [cmd, args] = argv;
  const r = await ports.exec(cmd, args, opts);
  if (!allowNonZero && r.code !== 0) {
    throw new Error(`${label} failed (exit ${r.code}): ${(r.stderr || r.stdout || '').slice(-600)}`);
  }
  return r;
}

// ---------------------------------------------------------------------------
// Core probe flow (identical code path for real ports and self-test fake ports)
// ---------------------------------------------------------------------------

export async function executeMobileSpike(ports, opts = {}) {
  const nameSuffix = opts.nameSuffix || crypto.randomBytes(4).toString('hex');
  const requestedName = `${PREFIX}${nameSuffix}`;
  const report = {
    ok: false,
    mode: opts.launchdChild ? 'execute-launchd-child' : 'execute',
    pid: process.pid,
    ppid: process.ppid,
    launchctlManagerName: null,
    termEnv: process.env.TERM || null,
    sshTtyEnv: process.env.SSH_TTY || null,
    requestedName,
    newUdid: null,
    steps: {},
    timings: {},
    cleanup: { attempted: [], errors: [] },
    safety: { u0Count: 0, u0Preserved: null, u0Missing: [], u0StateChanges: [], nonOwnedActionsBlocked: true },
    notes: [],
  };

  // Non-interactive managername probe (pure query, no device side effect)
  if (ports.execManagerName !== false) {
    try {
      const r = await ports.exec(CMD.launchctl, ['managername'], { timeoutMs: 5000 });
      report.launchctlManagerName = (r.stdout || '').trim() || null;
    } catch {}
  }

  const listDevices = async () => {
    const r = await runChecked(ports, simctlArgv(['list', 'devices', '-j']), { timeoutMs: 30_000 }, 'simctl list devices');
    const parsed = tryParseJson(r.stdout);
    if (!parsed) throw new Error('simctl list devices -j did not return valid JSON');
    return extractSimDevices(parsed);
  };

  const before = await listDevices();
  const u0 = new Set(before.keys());
  const u0States = new Map([...before.entries()].map(([u, d]) => [u, d.state]));
  report.safety.u0Count = u0.size;

  let createdUdid = null;
  let ownershipVerified = false;
  let persistent = null;

  const assertOwnedAction = (targetUdid, action) => {
    if (!targetUdid || typeof targetUdid !== 'string') {
      throw new SimSafetyError('invalid_target_udid', `Refusing ${action}: target UDID is empty`);
    }
    if (u0.has(targetUdid)) {
      throw new SimSafetyError('u0_device_forbidden', `Refusing ${action}: UDID ${targetUdid} belongs to pre-run set U0`);
    }
    if (!ownershipVerified || targetUdid !== createdUdid || targetUdid !== report.newUdid) {
      throw new SimSafetyError('unowned_udid_forbidden', `Refusing ${action}: UDID ${targetUdid} is not the verified owned device created by this run`);
    }
    if (!requestedName.startsWith(PREFIX)) {
      throw new SimSafetyError('name_prefix_forbidden', `Refusing ${action}: device name lacks ${PREFIX} prefix`);
    }
  };

  try {
    // 1. Runtime & device type
    const rtRes = await runChecked(ports, simctlArgv(['list', 'runtimes', '-j']), { timeoutMs: 30_000 }, 'simctl list runtimes');
    const runtimes = (tryParseJson(rtRes.stdout)?.runtimes || []).filter((r) => r.identifier?.includes('SimRuntime.iOS') && r.isAvailable !== false);
    if (!runtimes.length) throw new Error('No available iOS runtime found');
    const runtime = runtimes[runtimes.length - 1];

    let deviceTypeId = opts.deviceTypeId || null;
    if (!deviceTypeId) {
      const dtRes = await runChecked(ports, simctlArgv(['list', 'devicetypes', '-j']), { timeoutMs: 30_000 }, 'simctl list devicetypes', true);
      const dts = tryParseJson(dtRes.stdout)?.devicetypes || [];
      const preferred = dts.find((d) => /iPhone 17 Pro$/.test(d.name)) || dts.find((d) => /iPhone 16$/.test(d.name)) || dts.find((d) => /iPhone/.test(d.name));
      deviceTypeId = preferred?.identifier || 'com.apple.CoreSimulator.SimDeviceType.iPhone-16';
    }
    report.steps.runtime = runtime.identifier;
    report.steps.deviceTypeId = deviceTypeId;

    // 2. Create new simulator with WB-Spike- prefix
    const createRes = await runChecked(ports, simctlArgv(['create', requestedName, deviceTypeId, runtime.identifier]), { timeoutMs: 60_000 }, 'simctl create');
    createdUdid = createRes.stdout.trim().split(/\s+/)[0];
    if (!createdUdid) throw new Error('simctl create returned empty UDID');
    report.newUdid = createdUdid;

    // U_new = U1 - U0 check + exact name prefix verification BEFORE any boot/tap/shutdown/delete
    const afterCreate = await listDevices();
    const u1 = new Set(afterCreate.keys());
    const uNew = new Set([...u1].filter((u) => !u0.has(u)));
    const row = afterCreate.get(createdUdid);
    if (u0.has(createdUdid)) {
      throw new SimSafetyError('u0_collision', `simctl create returned UDID ${createdUdid} which is already in pre-existing U0! Refusing all touch/delete.`);
    }
    if (!uNew.has(createdUdid)) {
      throw new SimSafetyError('not_in_u_new', `Created UDID ${createdUdid} is not in U_new = U1 - U0`);
    }
    if (!row || !row.name.startsWith(PREFIX) || row.name !== requestedName) {
      throw new SimSafetyError('name_prefix_mismatch', `Device ${createdUdid} name "${row?.name}" does not equal expected "${requestedName}" with ${PREFIX} prefix`);
    }
    ownershipVerified = true;
    report.steps.createdVerified = true;

    // 3. Boot & bootstatus (180s timeout)
    await runChecked(ports, simctlArgv(['boot', createdUdid]), { timeoutMs: 60_000 }, 'simctl boot');
    await runChecked(ports, simctlArgv(['bootstatus', createdUdid, '-b']), { timeoutMs: 180_000 }, 'simctl bootstatus -b');
    report.steps.booted = true;

    // baguette list --json must see new UDID
    const bagListRes = await runChecked(ports, baguetteArgv(['list', '--json']), { timeoutMs: 30_000 }, 'baguette list --json');
    const bagUdids = extractBaguetteUdids(tryParseJson(bagListRes.stdout));
    report.steps.baguetteListRecognized = bagUdids.has(createdUdid);
    if (!bagUdids.has(createdUdid)) {
      report.notes.push('baguette list --json did not include newUdid (continuing to describe-ui probe to diagnose)');
    }

    // 4. Launch Settings and read affordances
    const launchRes = await runChecked(
      ports,
      baguetteArgv(['launch', '--udid', createdUdid, '--bundle-id', SETTINGS_BUNDLE, '--relaunch', '--then-describe-ui']),
      { timeoutMs: 60_000 },
      'baguette launch Settings',
    );
    report.steps.settingsLaunched = true;

    const descRes = await runChecked(ports, baguetteArgv(['describe-ui', '--udid', createdUdid]), { timeoutMs: 45_000 }, 'baguette describe-ui');
    const desc0 = tryParseJson(descRes.stdout) || {};
    report.steps.describeUiKeys = Object.keys(desc0);
    report.steps.screen = desc0.screen ? { width: desc0.screen.width, height: desc0.screen.height } : null;

    const affordances = collectAffordanceNames(desc0);
    const candidates = ['General', '通用', 'Software Update', '软件更新'];
    const targetLabel = candidates.find((c) => affordances.some((a) => a === c || a.includes(c)))
      || (affordances.length ? affordances[0] : 'General');
    report.steps.chosenMenuLabel = targetLabel;
    const subpageMarkers = ['About', '关于本机', 'Software Update', '软件更新', 'iPhone Storage', 'iPhone 储存空间'];

    // Helper: reset Settings root deterministically without guessing back button label
    const resetSettings = async () => {
      await runChecked(ports, baguetteArgv(['launch', '--udid', createdUdid, '--bundle-id', SETTINGS_BUNDLE, '--relaunch', '--then-describe-ui']), { timeoutMs: 60_000 }, 'baguette relaunch Settings');
    };
    const verifySubpage = (tapJson, label, phase) => {
      const obj = tapJson && typeof tapJson === 'object' ? tapJson : {};
      const txt = `${screenTextOf(obj)} ${JSON.stringify(obj.affordances || [])}`;
      const changed = obj.changed === true;
      const markerFound = subpageMarkers.some((m) => txt.includes(m));
      return {
        phase,
        okFlag: obj.ok !== false,
        changed,
        markerFound,
        navigated: obj.ok !== false && (changed || markerFound),
        hint: obj.hint || null,
        answerPreview: JSON.stringify(obj).slice(0, 500),
        label,
      };
    };

    // 5a. Accessibility tap (no --touch)
    assertOwnedAction(createdUdid, 'tap-a11y');
    const tapA11y = await runChecked(
      ports,
      baguetteArgv(['tap', '--udid', createdUdid, '--label', targetLabel, '--then-describe-ui']),
      { timeoutMs: 45_000 },
      'baguette tap --label (accessibility)',
    );
    report.steps.accessibilityTap = verifySubpage(tryParseJson(tapA11y.stdout), targetLabel, 'accessibility');

    // 5b. Real finger --touch tap on same/harmless item (reset Settings root first)
    await resetSettings();
    assertOwnedAction(createdUdid, 'tap-touch');
    const tapTouch = await runChecked(
      ports,
      baguetteArgv(['tap', '--udid', createdUdid, '--label', targetLabel, '--touch', '--then-describe-ui']),
      { timeoutMs: 45_000 },
      'baguette tap --label --touch',
    );
    report.steps.touchTap = verifySubpage(tryParseJson(tapTouch.stdout), targetLabel, 'touch');

    // 6. Persistent `baguette input --udid <newUdid>` session: 3 sequential JSON requests + latency comparison
    await resetSettings();
    assertOwnedAction(createdUdid, 'persistent-input');
    const singleShotTimes = [];
    for (let i = 0; i < 3; i++) {
      const t0 = performance.now();
      await runChecked(ports, baguetteArgv(['describe-ui', '--udid', createdUdid, '--short']), { timeoutMs: 45_000 }, `single describe-ui #${i + 1}`);
      singleShotTimes.push(Math.round((performance.now() - t0) * 100) / 100);
    }

    persistent = ports.spawnPersistent(CMD.baguette, ['input', '--udid', createdUdid], { timeoutMs: 60_000 });
    const reqs = [
      { type: 'describe_ui', short: true },
      { type: 'tap', label: targetLabel, touch: true, then_describe_ui: true },
      { type: 'describe_ui', short: true },
    ];
    const streamResults = [];
    let inputSurfaceFailureObserved = false;
    for (let i = 0; i < reqs.length; i++) {
      try {
        const r = await persistent.request(reqs[i], 30_000);
        streamResults.push({ index: i, kind: reqs[i].type, rttMs: Math.round(r.rttMs * 100) / 100, ok: r.reply?.ok !== false, changed: r.reply?.changed ?? null, replyType: r.reply?.type || null, error: r.reply?.error || null });
        if (r.reply && r.reply.ok === false) inputSurfaceFailureObserved = true;
        if (i === 1 && r.reply && r.reply.ok !== false && r.reply.changed === false) inputSurfaceFailureObserved = true;
      } catch (e) {
        streamResults.push({ index: i, kind: reqs[i].type, error: String(e.message || e) });
        inputSurfaceFailureObserved = true;
      }
    }
    await persistent.close();
    persistent = null;

    report.steps.persistentInput = {
      results: streamResults,
      singleShotDescribeUiMs: singleShotTimes,
      singleShotAvgMs: Math.round((singleShotTimes.reduce((a, b) => a + b, 0) / singleShotTimes.length) * 100) / 100,
      streamAvgRttMs: Math.round((streamResults.filter((r) => r.rttMs).reduce((a, r) => a + r.rttMs, 0) / Math.max(1, streamResults.filter((r) => r.rttMs).length)) * 100) / 100,
    };

    // Only invoke `baguette heal` on OUR verified newUdid when input surface failure was observed.
    report.steps.healInvoked = false;
    if (inputSurfaceFailureObserved && !report.steps.touchTap.navigated) {
      assertOwnedAction(createdUdid, 'heal');
      report.notes.push('Input surface failure observed on owned device only: invoking baguette heal --udid <newUdid>, which restarts SpringBoard (~4s) and kills running apps on THIS device.');
      try {
        await runChecked(ports, baguetteArgv(['heal', '--udid', createdUdid]), { timeoutMs: 60_000 }, 'baguette heal (owned newUdid only)', true);
        report.steps.healInvoked = true;
        report.steps.healNote = 'Restarted SpringBoard on WB-Spike device only; re-launching Settings afterwards.';
        await sleepMs(4500);
        await resetSettings();
        const afterHeal = await runChecked(ports, baguetteArgv(['describe-ui', '--udid', createdUdid]), { timeoutMs: 45_000 }, 'describe-ui after heal');
        report.steps.afterHealDescribeUiOk = tryParseJson(afterHeal.stdout) !== null;
      } catch (e) {
        report.steps.healError = String(e.message || e);
      }
    }

    report.ok = report.steps.touchTap.navigated || report.steps.accessibilityTap.navigated;
    if (!report.ok) report.notes.push('Neither tap produced verified navigation/change in subsequent describe-ui — NOT reporting a false pass.');
  } catch (e) {
    report.error = { name: e.name || 'Error', reasonCode: e.reasonCode || null, message: String(e.message || e) };
  } finally {
    if (persistent) {
      try { await persistent.close(); } catch {}
    }
    // Cleanup ONLY the verified owned newUdid. Each action in its own try/catch so a throwing `delete`
    // never prevents `shutdown` (and vice versa).
    if (createdUdid && ownershipVerified && !u0.has(createdUdid) && createdUdid === report.newUdid) {
      for (const action of ['shutdown', 'delete']) {
        report.cleanup.attempted.push(action);
        try {
          // Re-assert ownership before each destructive call (throws SimSafetyError if invariants broken)
          assertOwnedAction(createdUdid, `cleanup-${action}`);
          const r = await runChecked(ports, simctlArgv([action, createdUdid]), { timeoutMs: 60_000 }, `cleanup ${action}`, true);
          report.cleanup[action] = { code: r.code, stderr: (r.stderr || '').slice(-200) };
          if (r.code !== 0 && action === 'delete') {
            report.cleanup.errors.push(`simctl delete exited ${r.code}: ${(r.stderr || '').slice(-200)}`);
          }
        } catch (e) {
          report.cleanup.errors.push(`${action} threw: ${String(e.message || e)}`);
        }
      }
    }

    // Verify U0 unchanged and (if delete succeeded) newUdid gone — never remediate by touching U0 devices!
    try {
      const afterAll = await listDevices();
      const missing = [...u0].filter((u) => !afterAll.has(u));
      const stateChanges = [...u0].filter((u) => afterAll.has(u) && afterAll.get(u).state !== u0States.get(u)).map((u) => ({ udid: u, before: u0States.get(u), after: afterAll.get(u).state }));
      report.safety.u0Missing = missing;
      report.safety.u0StateChanges = stateChanges;
      report.safety.u0Preserved = missing.length === 0 && stateChanges.length === 0;
      report.cleanup.newUdidStillPresent = afterAll.has(createdUdid || '');
    } catch (e) {
      report.safety.u0Preserved = false;
      report.cleanup.errors.push(`final list failed: ${String(e.message || e)}`);
    }
    if (report.safety.u0Preserved === false) {
      report.ok = false;
      report.error = report.error || { name: 'SimSafetyError', reasonCode: 'u0_mutated', message: 'Pre-existing simulator U0 changed during spike!' };
    }
  }

  return report;
}

function sleepMs(ms) {
  return new Promise((r) => setTimeout(r, ms));
}

// ---------------------------------------------------------------------------
// launchd gui/<uid> temporary LaunchAgent wrapper (only own label, bootout in finally)
// ---------------------------------------------------------------------------

export function xmlEscape(s) {
  return String(s).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
}

export function buildLaunchdPlan({ uid, labelSuffix, nodePath, scriptPath, workDir, extraEnv = {} }) {
  const label = `com.workbench.spike.mobile-${labelSuffix}`;
  const resultPath = path.join(workDir, 'launchd-child-result.json');
  const outPath = path.join(workDir, 'launchd-stdout.log');
  const errPath = path.join(workDir, 'launchd-stderr.log');
  const plistPath = path.join(workDir, `${label}.plist`);
  const args = [nodePath, scriptPath, '--execute', '--launchd-child', resultPath];
  const envObj = { PATH: process.env.PATH || '/opt/homebrew/bin:/usr/bin:/bin', [SIM_ENV]: '1', ...extraEnv };
  const envXml = Object.entries(envObj).map(([k, v]) => `      <key>${xmlEscape(k)}</key><string>${xmlEscape(v)}</string>`).join('\n');
  const plist = `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>${xmlEscape(label)}</string>
  <key>ProgramArguments</key>
  <array>
${args.map((a) => `    <string>${xmlEscape(a)}</string>`).join('\n')}
  </array>
  <key>RunAtLoad</key><true/>
  <key>ProcessType</key><string>Interactive</string>
  <key>EnvironmentVariables</key>
  <dict>
${envXml}
  </dict>
  <key>StandardOutPath</key><string>${xmlEscape(outPath)}</string>
  <key>StandardErrorPath</key><string>${xmlEscape(errPath)}</string>
</dict>
</plist>
`;
  return {
    label,
    domainTarget: `gui/${uid}`,
    serviceTarget: `gui/${uid}/${label}`,
    plistPath,
    resultPath,
    outPath,
    errPath,
    plist,
    bootstrapArgv: [CMD.launchctl, ['bootstrap', `gui/${uid}`, plistPath]],
    bootoutArgv: [CMD.launchctl, ['bootout', `gui/${uid}/${label}`]],
  };
}

async function runLaunchdComparison(ports, baseOpts) {
  const uid = typeof process.getuid === 'function' ? process.getuid() : 501;
  const suffix = crypto.randomBytes(4).toString('hex');
  const workDir = fs.mkdtempSync(path.join(os.tmpdir(), `wb-sim-launchd-${suffix}-`));
  const plan = buildLaunchdPlan({
    uid,
    labelSuffix: suffix,
    nodePath: process.execPath,
    scriptPath: SCRIPT_PATH,
    workDir,
    extraEnv: { ...baseOpts.env || {} },
  });
  const comparison = { attempted: true, label: plan.label, serviceTarget: plan.serviceTarget, bootstrapped: false, bootoutAttempted: false, childReport: null, error: null };
  try {
    fs.writeFileSync(plan.plistPath, plan.plist, { mode: 0o600 });
    await runChecked(ports, plan.bootstrapArgv, { timeoutMs: 30_000 }, 'launchctl bootstrap own gui agent');
    comparison.bootstrapped = true;
    const deadline = Date.now() + 200_000;
    while (Date.now() < deadline) {
      if (fs.existsSync(plan.resultPath)) {
        try {
          comparison.childReport = JSON.parse(fs.readFileSync(plan.resultPath, 'utf8'));
          break;
        } catch {
          // child may still be writing; retry
        }
      }
      await sleepMs(250);
    }
    if (!comparison.childReport) {
      comparison.error = 'Timed out waiting for launchd child result JSON (or child failed before writing report)';
      try {
        const printR = await ports.exec(CMD.launchctl, ['print', plan.serviceTarget], { timeoutMs: 10_000 });
        comparison.launchctlPrintTail = (printR.stdout || printR.stderr || '').slice(-1500);
      } catch {}
    }
  } catch (e) {
    comparison.error = String(e.message || e);
  } finally {
    comparison.bootoutAttempted = true;
    try {
      await runChecked(ports, plan.bootoutArgv, { timeoutMs: 15_000 }, 'launchctl bootout own label', true);
    } catch (e) {
      comparison.bootoutError = String(e.message || e);
    }
    try { fs.rmSync(workDir, { recursive: true, force: true }); } catch {}
  }
  return comparison;
}

// ---------------------------------------------------------------------------
// Self-test using in-memory fake simctl / baguette ports
// ---------------------------------------------------------------------------

function makeFakeSimWorld(config = {}) {
  // U0 has two pre-existing devices: one booted, one shutdown.
  const devices = new Map([
    ['UDID-USER-1', { udid: 'UDID-USER-1', name: 'iPhone 17 Pro', state: 'Booted', runtime: 'com.apple.CoreSimulator.SimRuntime.iOS-26-3' }],
    ['UDID-USER-2', { udid: 'UDID-USER-2', name: 'iPhone 16', state: 'Shutdown', runtime: 'com.apple.CoreSimulator.SimRuntime.iOS-26-3' }],
  ]);
  const calls = [];
  let createdCount = 0;
  let tapCounter = 0;

  const toListJson = () => {
    const out = { devices: { 'com.apple.CoreSimulator.SimRuntime.iOS-26-3': [...devices.values()].map((d) => ({ ...d })) } };
    return JSON.stringify(out);
  };

  const ports = {
    exec: async (cmd, args) => {
      calls.push([cmd, ...args]);
      const key = `${cmd} ${args.join(' ')}`;
      if (cmd === CMD.launchctl && args[0] === 'managername') return { code: 0, stdout: 'Aqua\n', stderr: '', durationMs: 1 };
      if (cmd === CMD.simctl && args[0] === 'simctl' && args[1] === 'list' && args[2] === 'devices') {
        if (config.mutateU0OnList && calls.filter((c) => c.includes('devices')).length > 1) {
          devices.get('UDID-USER-1').state = 'Shutdown'; // simulate external/pre-existing device altered
        }
        return { code: 0, stdout: toListJson(), stderr: '', durationMs: 1 };
      }
      if (cmd === CMD.simctl && args[1] === 'list' && args[2] === 'runtimes') {
        return { code: 0, stdout: JSON.stringify({ runtimes: [{ identifier: 'com.apple.CoreSimulator.SimRuntime.iOS-26-3', isAvailable: true }] }), stderr: '', durationMs: 1 };
      }
      if (cmd === CMD.simctl && args[1] === 'list' && args[2] === 'devicetypes') {
        return { code: 0, stdout: JSON.stringify({ devicetypes: [{ identifier: 'dt-iphone', name: 'iPhone 17 Pro' }] }), stderr: '', durationMs: 1 };
      }
      if (cmd === CMD.simctl && args[1] === 'create') {
        createdCount++;
        const nameArg = args[2];
        const newUdid = config.createReturnsExistingUdid ? 'UDID-USER-1' : `UDID-NEW-${createdCount}`;
        const reportedName = config.createWrongName ? 'UserOwnedPhone' : nameArg;
        if (!devices.has(newUdid)) devices.set(newUdid, { udid: newUdid, name: reportedName, state: 'Shutdown', runtime: 'com.apple.CoreSimulator.SimRuntime.iOS-26-3' });
        return { code: 0, stdout: `${newUdid}\n`, stderr: '', durationMs: 5 };
      }
      if (cmd === CMD.simctl && (args[1] === 'boot' || args[1] === 'bootstatus')) {
        const u = args[2];
        if (devices.has(u)) devices.get(u).state = 'Booted';
        return { code: 0, stdout: '', stderr: '', durationMs: 1 };
      }
      if (cmd === CMD.simctl && (args[1] === 'shutdown' || args[1] === 'delete')) {
        const u = args[2];
        if (config.failShutdown && args[1] === 'shutdown' && u.startsWith('UDID-NEW')) throw new Error('injected shutdown failure');
        if (args[1] === 'shutdown') {
          if (devices.has(u)) devices.get(u).state = 'Shutdown';
          return { code: 0, stdout: '', stderr: '', durationMs: 1 };
        }
        if (config.failDelete && u.startsWith('UDID-NEW')) throw new Error('injected delete failure');
        if (config.failDeleteNonZero && u.startsWith('UDID-NEW')) return { code: 1, stdout: '', stderr: 'injected delete exit 1', durationMs: 1 };
        devices.delete(u);
        return { code: 0, stdout: '', stderr: '', durationMs: 1 };
      }
      if (cmd === CMD.baguette && args[0] === 'list') {
        return { code: 0, stdout: JSON.stringify({ running: [...devices.values()].filter((d) => d.state === 'Booted'), available: [...devices.values()] }), stderr: '', durationMs: 1 };
      }
      if (cmd === CMD.baguette && args[0] === 'launch') {
        return { code: 0, stdout: JSON.stringify({ ok: true, affordances: [{ name: 'General' }, { name: 'About' }], screen: { width: 402, height: 874 } }), stderr: '', durationMs: 1 };
      }
      if (cmd === CMD.baguette && args[0] === 'describe-ui') {
        return { code: 0, stdout: JSON.stringify({ screen: { width: 402, height: 874 }, affordances: [{ name: 'General' }, { name: 'About' }], text: ['Settings', 'General', 'About'] }), stderr: '', durationMs: 1 };
      }
      if (cmd === CMD.baguette && args[0] === 'tap') {
        tapCounter++;
        return { code: 0, stdout: JSON.stringify({ ok: true, changed: true, text: ['General', 'About', 'Software Update'], affordances: [{ name: 'About' }] }), stderr: '', durationMs: 1 };
      }
      if (cmd === CMD.baguette && args[0] === 'heal') {
        return { code: 0, stdout: '{"ok":true}', stderr: '', durationMs: 1 };
      }
      if (cmd === CMD.launchctl && (args[0] === 'bootstrap' || args[0] === 'bootout' || args[0] === 'print')) {
        return { code: 0, stdout: 'ok\n', stderr: '', durationMs: 1 };
      }
      throw new Error(`Unexpected fake port exec call: ${key}`);
    },
    spawnPersistent: (cmd, args) => {
      calls.push(['persistent', cmd, ...args]);
      return {
        pid: 99999,
        async request(obj) {
          if (obj.type === 'describe_ui') return { reply: { ok: true, type: 'describe_ui_result', text: ['Settings', 'General'], affordances: [{ name: 'General' }] }, rttMs: 12 };
          return { reply: { ok: true, changed: true, text: ['General', 'About'], affordances: [{ name: 'About' }] }, rttMs: 18 };
        },
        async close() {},
        stderrTail: () => '',
      };
    },
  };
  return { ports, calls, devices };
}

function runSelfTest() {
  const results = [];
  const check = (name, cond, detail = '') => {
    results.push({ name, ok: !!cond, detail });
  };
  return (async () => {
    // Case 1: create returns UDID that belongs to pre-run U0 -> refuse before any tap/delete, never touch U0 device!
    {
      const w = makeFakeSimWorld({ createReturnsExistingUdid: true });
      const r = await executeMobileSpike(w.ports, { nameSuffix: 'selftest1' });
      const taps = w.calls.filter((c) => c[1] === 'tap' || c[1] === 'input' || (Array.isArray(c) && c[0] === 'persistent'));
      const deletesOrShutdowns = w.calls.filter((c) => c[0] === 'xcrun' && c[1] === 'simctl' && ['delete', 'shutdown', 'boot', 'bootstatus'].includes(c[2]));
      check('U0 collision rejected with SimSafetyError u0_collision', r.error?.name === 'SimSafetyError' && r.error?.reasonCode === 'u0_collision', JSON.stringify(r.error));
      check('U0 collision emitted ZERO tap/input calls', taps.length === 0, JSON.stringify(taps));
      check('U0 collision emitted ZERO delete/shutdown/boot calls on any device', deletesOrShutdowns.length === 0, JSON.stringify(deletesOrShutdowns));
      check('U0 collision U0 preserved', r.safety.u0Preserved === true && w.devices.size === 2);
    }

    // Case 2: create returns fresh UDID but device name lacks WB-Spike- prefix -> refuse before any tap/delete!
    {
      const w = makeFakeSimWorld({ createWrongName: true });
      const r = await executeMobileSpike(w.ports, { nameSuffix: 'selftest2' });
      const taps = w.calls.filter((c) => c[1] === 'tap' || c[1] === 'input');
      const destructive = w.calls.filter((c) => c[0] === 'xcrun' && c[1] === 'simctl' && ['delete', 'shutdown', 'boot', 'bootstatus'].includes(c[2]));
      check('Missing WB-Spike- prefix rejected with name_prefix_mismatch', r.error?.name === 'SimSafetyError' && r.error?.reasonCode === 'name_prefix_mismatch', JSON.stringify(r.error));
      check('Missing prefix emitted ZERO tap/delete/shutdown/boot calls', taps.length === 0 && destructive.length === 0, JSON.stringify(destructive));
      check('Non-prefixed device left untouched (still in map, not deleted)', w.devices.size === 3);
    }

    // Case 3: happy path on fake world — normal run creates only its own device, cleans only its own device, U0 unchanged.
    {
      const w = makeFakeSimWorld();
      const r = await executeMobileSpike(w.ports, { nameSuffix: 'selftest3' });
      check('Happy path fake run reports ok', r.ok === true, JSON.stringify(r.error));
      const cleanTargets = w.calls.filter((c) => c[0] === 'xcrun' && c[1] === 'simctl' && (c[2] === 'shutdown' || c[2] === 'delete')).map((c) => c[3]);
      check('Cleanup only targeted own newUdid', cleanTargets.length === 2 && cleanTargets.every((u) => u === r.newUdid && !u.startsWith('UDID-USER')), JSON.stringify(cleanTargets));
      check('Fake happy path U0 preserved', r.safety.u0Preserved === true && w.devices.size === 2);
    }

    // Case 4: delete throws during cleanup -> cleaner still attempts shutdown and touches no other UDID.
    {
      const w = makeFakeSimWorld({ failDelete: true });
      const r = await executeMobileSpike(w.ports, { nameSuffix: 'selftest4' });
      const cleanOps = w.calls.filter((c) => c[0] === 'xcrun' && c[1] === 'simctl' && (c[2] === 'shutdown' || c[2] === 'delete'));
      const shutdowns = cleanOps.filter((c) => c[2] === 'shutdown');
      const targets = cleanOps.map((c) => c[3]);
      check('Delete throw recorded in cleanup.errors (or non-zero)', r.cleanup.errors.some((e) => e.includes('delete')), JSON.stringify(r.cleanup.errors));
      check('Delete throw still attempted shutdown', shutdowns.length >= 1, JSON.stringify(cleanOps));
      check('Delete throw touched only newUdid (never U0 UDIDs)', targets.length >= 2 && targets.every((u) => u === r.newUdid), JSON.stringify(targets));
      check('Delete throw does not mutate U0 (user devices intact)', w.devices.has('UDID-USER-1') && w.devices.has('UDID-USER-2'));
    }

    // Case 4b: shutdown ALSO throws first -> delete still attempted (independent try/catch in both directions).
    {
      const w = makeFakeSimWorld({ failShutdown: true });
      const r = await executeMobileSpike(w.ports, { nameSuffix: 'selftest4b' });
      const cleanOps = w.calls.filter((c) => c[0] === 'xcrun' && c[1] === 'simctl' && (c[2] === 'shutdown' || c[2] === 'delete'));
      check('Shutdown throw still attempted delete', cleanOps.some((c) => c[2] === 'delete') && r.cleanup.errors.some((e) => e.includes('shutdown')), JSON.stringify(cleanOps));
    }

    // Case 5: U0 device externally mutated -> script flags u0Preserved=false and ok=false.
    {
      const w = makeFakeSimWorld({ mutateU0OnList: true });
      const r = await executeMobileSpike(w.ports, { nameSuffix: 'selftest5' });
      check('External U0 state change detected and fails report', r.safety.u0Preserved === false && r.ok === false, JSON.stringify(r.safety));
    }

    // Case 6: launchd plan only targets own label & escapes XML properly
    {
      const plan = buildLaunchdPlan({ uid: 501, labelSuffix: 'abc&<1>', nodePath: '/usr/local/bin/node', scriptPath: '/tmp/a&b/probe.mjs', workDir: '/tmp/wb l' });
      check('Launchd label & serviceTarget scoped to gui/uid own label', plan.serviceTarget.startsWith('gui/501/com.workbench.spike.mobile-') && plan.bootstrapArgv[1][0] === 'bootstrap' && plan.bootoutArgv[1][0] === 'bootout');
      check('Launchd XML escapes special characters', plan.plist.includes('a&amp;b') && !plan.plist.includes('a&b'));
    }

    // Case 7: real CLI guard checks via subprocess (no fake needed — env missing must exit non-zero with zero side effects)
    const cleanEnv = { ...process.env };
    delete cleanEnv[SIM_ENV];
    const rExec = spawnSync(process.execPath, [SCRIPT_PATH, '--execute'], { env: cleanEnv, encoding: 'utf8', timeout: 15_000 });
    check('CLI --execute without WB_RUN_SIM_TESTS=1 exits non-zero', rExec.status !== 0 && rExec.status !== null, `status=${rExec.status}`);
    check('CLI refusal message names WB_RUN_SIM_TESTS', (rExec.stderr + rExec.stdout).includes(SIM_ENV));

    const rLaunchd = spawnSync(process.execPath, [SCRIPT_PATH, '--execute', '--test-launchd'], { env: cleanEnv, encoding: 'utf8', timeout: 15_000 });
    check('CLI --execute --test-launchd without env also exits non-zero', rLaunchd.status !== 0);

    const failed = results.filter((r) => !r.ok);
    for (const r of results) {
      process.stdout.write(`${r.ok ? 'PASS' : 'FAIL'}  ${r.name}${r.ok ? '' : ' :: ' + r.detail}\n`);
    }
    if (failed.length) {
      process.stderr.write(`probe-mobile-sim --self-test FAILED (${failed.length}/${results.length})\n`);
      return 1;
    }
    process.stdout.write(`probe-mobile-sim --self-test OK (${results.length} assertions passed, 100% offline)\n`);
    return 0;
  })();
}

// ---------------------------------------------------------------------------
// Plan printer & main
// ---------------------------------------------------------------------------

function printDryRun(opts) {
  const lines = [
    'M0-MOB-01 mobile simulator baguette spike (DRY RUN — nothing spawned, zero simctl/baguette invocations)',
    `Safety prefix: ${PREFIX}  |  Required env for --execute: ${SIM_ENV}=1`,
    'Safety invariants:',
    '  1. Snapshot U0 = all existing simulator UDIDs (+ power states) via `xcrun simctl list devices -j` before creating anything.',
    `  2. Create ONE simulator named ${PREFIX}<random>; verify newUdid NOT in U0, in U_new = U1 - U0, and name === requestedName with ${PREFIX} prefix.`,
    '  3. Before EVERY mutating call (boot/tap/input/heal/shutdown/delete) assert target UDID is owned newUdid and NOT in U0 (SimSafetyError otherwise).',
    '  4. Never touch U0 devices, never run `simctl shutdown` without UDID (would shut down all user sims), never pass wildcard UDIDs.',
    '  5. `baguette heal` (restarts SpringBoard, kills apps) ONLY on owned newUdid when input-surface failure is observed.',
    'Steps planned under --execute:',
    `  1. simctl create <${PREFIX}suffix> <deviceType> <iOS runtime> ; boot + bootstatus -b (180s timeout)`,
    '  2. baguette list --json (confirm newUdid visible)',
    `  3. baguette launch --udid <newUdid> --bundle-id ${SETTINGS_BUNDLE} --relaunch --then-describe-ui ; baguette describe-ui --udid <newUdid>`,
    `  4. Accessibility tap: baguette tap --udid <newUdid> --label <General> --then-describe-ui (assert changed / subpage marker, never just ok:true)`,
    '  5. Real touch tap: baguette tap --udid <newUdid> --label <General> --touch --then-describe-ui (same assertion)',
    '  6. Persistent session: spawn `baguette input --udid <newUdid>` (pipes, non-TTY) -> send 3 sequential JSON requests',
    '     (describe_ui, tap with touch+then_describe_ui, describe_ui), measure per-request RTT vs 3 single-shot describe-ui --short process spawns.',
    '  7. finally: ONLY for owned newUdid run `simctl shutdown <newUdid>` and `simctl delete <newUdid>` (independent try/catch);',
    '     re-list devices and assert all U0 UDIDs still exist with unchanged power state.',
  ];
  if (opts.testLaunchd) {
    const plan = buildLaunchdPlan({ uid: 501, labelSuffix: '<hex>', nodePath: process.execPath, scriptPath: SCRIPT_PATH, workDir: '<TMP>' });
    lines.push('Launchd comparison (--test-launchd) additionally plans:');
    lines.push(`  - Write temporary plist ${plan.plistPath} (RunAtLoad, ProcessType=Interactive, ${SIM_ENV}=1)`);
    lines.push(`  - ${plan.bootstrapArgv.flat().join(' ')}`);
    lines.push('  - Wait for child report JSON (child itself re-runs full spike under launchd Aqua session and cleans its own newUdid)');
    lines.push(`  - Always unload own label in finally: ${plan.bootoutArgv.flat().join(' ')} (never touches any other label)`);
  }
  process.stdout.write(lines.join('\n') + '\n');
}

async function main() {
  const argv = process.argv.slice(2);
  let mode = 'dry-run';
  let testLaunchd = false;
  let launchdChildOut = null;
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === '--dry-run') mode = 'dry-run';
    else if (a === '--self-test') mode = 'self-test';
    else if (a === '--execute') mode = 'execute';
    else if (a === '--test-launchd') testLaunchd = true;
    else if (a === '--launchd-child') {
      launchdChildOut = argv[++i] || '';
      if (!launchdChildOut) throw new EnvGuardError('--launchd-child requires an output path');
      mode = 'launchd-child';
    } else if (a === '--help' || a === '-h') {
      process.stdout.write('Usage: probe-mobile-sim.mjs [--dry-run | --self-test | --execute [--test-launchd]]\n');
      return 0;
    } else {
      throw new EnvGuardError(`Unknown argument: ${a}`);
    }
  }

  if (mode === 'dry-run') {
    printDryRun({ testLaunchd });
    return 0;
  }
  if (mode === 'self-test') {
    if (testLaunchd) throw new EnvGuardError('--test-launchd is only valid together with --execute and WB_RUN_SIM_TESTS=1');
    return runSelfTest();
  }
  if (mode === 'launchd-child') {
    assertSimEnvAllowed(process.env);
    const ports = createNodePorts();
    const report = await executeMobileSpike(ports, { launchdChild: true });
    fs.writeFileSync(launchdChildOut, JSON.stringify(report, null, 2), { mode: 0o600 });
    return report.error?.name === 'SimSafetyError' ? 3 : (report.ok ? 0 : 1);
  }
  if (mode === 'execute') {
    // HARD GUARD before creating ports or running ANY command.
    assertSimEnvAllowed(process.env);
    const ports = createNodePorts();
    const report = await executeMobileSpike(ports);
    if (testLaunchd) {
      // Parent also runs its own desktop-context report first; then compares against a launchd-spawned run.
      report.launchdComparison = await runLaunchdComparison(ports, { env: { [SIM_ENV]: '1' } });
    }
    process.stdout.write(JSON.stringify(report, null, 2) + '\n');
    return report.error?.name === 'SimSafetyError' ? 3 : (report.ok ? 0 : 1);
  }
  return 2;
}

if (process.argv[1] && path.resolve(process.argv[1]) === SCRIPT_PATH) {
  main().then((code) => {
    process.exitCode = code ?? 0;
  }).catch((e) => {
    const code = typeof e?.exitCode === 'number' ? e.exitCode : 1;
    process.stderr.write(`probe-mobile-sim error (${e?.name || 'Error'}${e?.reasonCode ? ':' + e.reasonCode : ''}): ${e?.message || e}\n`);
    process.exitCode = code;
  });
}
