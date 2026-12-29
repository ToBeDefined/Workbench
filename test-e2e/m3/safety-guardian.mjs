// Safety guardian for simulator E2E suites. Pure Node ESM, zero workspace dependencies so it can run in bare CI.
// Core rule: two-phase cleanup — validate EVERY target against pre-suite snapshot and Pool-registration ledger
// before executing ANY destructive operation. Any violation aborts the guardian permanently and throws SafetyAbortError.
import path from 'node:path';

export class SafetyAbortError extends Error {
  constructor(message, details = {}) {
    super(message);
    this.name = 'SafetyAbortError';
    this.reasonCode = 'SIMULATOR_SAFETY_ABORT';
    this.details = details;
  }
}

export const E2E_DEVICE_NAME_PATTERN = /^wb[-_]e2e[-_]/i;

function normalizeDevice(d) {
  const nativeId = String(d.nativeId ?? d.udid ?? d.serial ?? '');
  const name = String(d.name ?? d.avdName ?? '');
  const platform = d.platform ? String(d.platform) : 'ios';
  const out = { nativeId, name, platform };
  if (typeof d.ownedByWorkbench === 'boolean') out.ownedByWorkbench = d.ownedByWorkbench;
  if (d.avdName !== undefined) out.avdName = String(d.avdName);
  if (d.avdHome !== undefined) out.avdHome = String(d.avdHome);
  return out;
}

export class SafetySimulatorGuardian {
  constructor({ listDevices, ops = {}, avdRoot = null, poolToken = 'default', now = () => Date.now() } = {}) {
    if (typeof listDevices !== 'function') throw new Error('SafetySimulatorGuardian requires listDevices function');
    this.listDevices = listDevices;
    this.ops = ops;
    this.avdRoot = avdRoot;
    this.poolToken = poolToken;
    this.now = now;

    this.beforeCaptured = false;
    this.beforeNativeIds = new Set();
    this.beforeIds = new Set();
    this.beforeCount = 0;

    this.ownedByNative = new Map();
    this.cleanedNativeIds = new Set();
    this.aborted = false;
    this.abortReason = null;
    this.cleanupRuns = 0;
    this.executedDestructiveOps = 0;
  }

  _requireNotAborted() {
    if (this.aborted) {
      throw new SafetyAbortError(`guardian is aborted (${this.abortReason}); destructive operations are permanently disabled`);
    }
  }

  _abort(message, details = {}) {
    this.aborted = true;
    this.abortReason = message;
    throw new SafetyAbortError(message, details);
  }

  async captureBeforeSnapshot() {
    if (this.beforeCaptured && this.ownedByNative.size > 0) {
      this._abort('cannot re-capture before-snapshot after Pool devices are already registered');
    }
    const raw = await this.listDevices();
    if (!Array.isArray(raw)) this._abort('listDevices did not return an array during before-snapshot');
    this.beforeNativeIds = new Set();
    this.beforeIds = new Set();
    for (const item of raw) {
      const d = normalizeDevice(item ?? {});
      if (!d.nativeId) this._abort('before-snapshot contains device without nativeId/udid');
      this.beforeNativeIds.add(d.nativeId);
      this.beforeIds.add(d.nativeId);
      if (d.name) this.beforeIds.add(d.name);
      if (d.avdName) this.beforeIds.add(d.avdName);
    }
    this.beforeCount = raw.length;
    this.beforeCaptured = true;
    return { count: raw.length, nativeIds: Array.from(this.beforeNativeIds) };
  }

  registerPoolCreations(items, opts = {}) {
    this._requireNotAborted();
    if (!this.beforeCaptured) {
      this._abort('Pool creations cannot be registered before capturing pre-suite device snapshot');
    }
    if (!Array.isArray(items) || items.length === 0) {
      this._abort('registerPoolCreations requires a non-empty array of Pool-returned devices');
    }

    const staged = [];
    const seenInBatch = new Set();
    for (const raw of items) {
      const d = normalizeDevice(raw ?? {});
      if (!d.nativeId) this._abort('Pool returned entry without nativeId/udid/serial — refusing to treat as newly created');
      const name = d.avdName ?? d.name ?? '';
      if (this.beforeIds.has(d.nativeId) || (name && this.beforeIds.has(name))) {
        this._abort('Pool/mock returned a device identifier that ALREADY existed in pre-suite snapshot (not created by this test)', {
          nativeId: d.nativeId,
          name,
        });
      }
      if (!E2E_DEVICE_NAME_PATTERN.test(name)) {
        this._abort('Pool/mock returned device name outside E2E naming contract (expected WB-E2E-* or wb_E2E-*)', {
          nativeId: d.nativeId,
          name,
        });
      }
      if (d.ownedByWorkbench === false) {
        this._abort('Pool/mock returned device flagged ownedByWorkbench=false', { nativeId: d.nativeId, name });
      }
      if (this.ownedByNative.has(d.nativeId) || seenInBatch.has(d.nativeId)) {
        this._abort('Pool creation nativeId duplicated across registrations', { nativeId: d.nativeId });
      }
      seenInBatch.add(d.nativeId);

      const rec = {
        nativeId: d.nativeId,
        name: d.name || name,
        platform: d.platform,
        ...(d.platform === 'android' ? { avdName: name || d.avdName } : {}),
        ...(d.avdHome !== undefined ? { avdHome: d.avdHome } : {}),
        registeredAt: this.now(),
      };
      if (rec.platform === 'android' && rec.avdHome) {
        this._validateAvdHomePath(rec.avdHome, rec.avdName, opts.avdRoot ?? this.avdRoot, (msg, det) => this._abort(msg, det));
      }
      staged.push(rec);
    }

    for (const rec of staged) this.ownedByNative.set(rec.nativeId, rec);
    return { registered: staged.length, totalOwned: this.ownedByNative.size };
  }

  _validateAvdHomePath(avdHome, avdName, avdRoot, abortFn) {
    const fail = abortFn ?? ((msg, det) => { throw new SafetyAbortError(msg, det); });
    if (!avdRoot) fail('avdRoot is required to validate Android avdHome removal path', { avdHome });
    const rootResolved = path.resolve(String(avdRoot));
    const homeResolved = path.resolve(String(avdHome));
    if (homeResolved === rootResolved || !homeResolved.startsWith(rootResolved + path.sep)) {
      fail('refusing avdHome path outside configured isolated avdRoot', { avdHome, avdRoot: rootResolved });
    }
    if (!avdName || path.basename(homeResolved) !== `${avdName}-home`) {
      fail('refusing avdHome whose basename does not match <avdName>-home', { avdHome, avdName });
    }
  }

  assertOwnedNativeId(nativeId) {
    this._requireNotAborted();
    if (this.beforeIds.has(nativeId)) {
      this._abort('attempted to use a pre-existing device as test-owned device', { nativeId });
    }
    const rec = this.ownedByNative.get(nativeId);
    if (!rec) {
      this._abort('attempted to use a device nativeId that was NOT registered from Pool creation in this run', { nativeId });
    }
    return rec;
  }

  async verifyCurrentInventorySafety() {
    this._requireNotAborted();
    const raw = await this.listDevices();
    if (!Array.isArray(raw)) this._abort('listDevices returned non-array during inventory safety check');
    for (const item of raw) {
      const d = normalizeDevice(item ?? {});
      const name = d.avdName ?? d.name;
      const isE2ENamed = E2E_DEVICE_NAME_PATTERN.test(name) || E2E_DEVICE_NAME_PATTERN.test(d.nativeId);
      if (isE2ENamed && !this.beforeIds.has(d.nativeId) && !this.beforeIds.has(name) && !this.ownedByNative.has(d.nativeId) && !this.cleanedNativeIds.has(d.nativeId)) {
        this._abort('found unregistered E2E-named device in current inventory (created outside tracked Pool)', {
          nativeId: d.nativeId,
          name,
        });
      }
    }
    return { ok: true, currentCount: raw.length };
  }

  async cleanup(opts = {}) {
    // Never run cleanup after an abort — even partial cleanups are forbidden once safety invariants failed.
    this._requireNotAborted();

    const candidateIds = opts.candidateNativeIds !== undefined
      ? Array.from(new Set(opts.candidateNativeIds))
      : Array.from(this.ownedByNative.keys());

    const currentRaw = await this.listDevices();
    if (!Array.isArray(currentRaw)) this._abort('listDevices returned non-array during cleanup pre-validation');
    const currentByNative = new Map(currentRaw.map((d) => [String(d.nativeId ?? d.udid ?? ''), d]));

    const validated = [];

    // Phase 1: validate ALL candidates and cross-check inventory BEFORE executing any destructive call.
    for (const id of candidateIds) {
      if (typeof id !== 'string' || !id) {
        this._abort('cleanup candidate id must be a non-empty string', { id });
      }
      if (this.beforeIds.has(id)) {
        this._abort('refusing to clean pre-existing device from pre-suite snapshot', { candidateNativeId: id });
      }
      const rec = this.ownedByNative.get(id);
      if (!rec) {
        this._abort('refusing to clean device that was NOT registered from Pool creation in this run', { candidateNativeId: id });
      }
      if (this.cleanedNativeIds.has(id)) continue;

      const cur = currentByNative.get(id);
      if (cur) {
        const curName = rec.platform === 'android'
          ? String(cur.avdName ?? rec.avdName ?? rec.name ?? '')
          : String(cur.name ?? '');
        if (cur.ownedByWorkbench === false) {
          this._abort('device now reports ownedByWorkbench=false; refusing cleanup of potentially user device', {
            nativeId: id,
            name: curName,
          });
        }
        if (!E2E_DEVICE_NAME_PATTERN.test(curName) && curName) {
          this._abort('device name changed to non-E2E pattern since registration; refusing cleanup', { nativeId: id, curName });
        }
      }

      if (rec.platform === 'android' && rec.avdHome) {
        this._validateAvdHomePath(rec.avdHome, rec.avdName, opts.avdRoot ?? this.avdRoot, (msg, det) => this._abort(msg, det));
      }

      validated.push({ id, rec, presentNow: Boolean(cur) });
    }

    await this.verifyCurrentInventorySafety();

    // Phase 2: execute validated cleanups only.
    this.cleanupRuns += 1;
    const cleaned = [];
    const failed = [];

    for (const { id, rec, presentNow } of validated) {
      try {
        if (rec.platform === 'android') {
          if (presentNow && typeof this.ops.killAndroid === 'function') {
            this.executedDestructiveOps += 1;
            await this.ops.killAndroid(id, rec);
          }
          if (typeof this.ops.stopAvdRecord === 'function') {
            try { await this.ops.stopAvdRecord(rec); } catch { /* process may already be dead */ }
          }
          if (rec.avdHome && typeof this.ops.removeAvdDir === 'function') {
            this.executedDestructiveOps += 1;
            await this.ops.removeAvdDir(rec.avdHome, rec);
          }
        } else {
          if (presentNow && typeof this.ops.shutdownIos === 'function') {
            try { await this.ops.shutdownIos(id, rec); } catch { /* already shutdown */ }
          }
          if (typeof this.ops.deleteIos === 'function') {
            this.executedDestructiveOps += 1;
            await this.ops.deleteIos(id, rec);
          }
        }
        this.ownedByNative.delete(id);
        this.cleanedNativeIds.add(id);
        cleaned.push(id);
      } catch (err) {
        failed.push({ nativeId: id, error: String(err?.message ?? err) });
      }
    }

    return { ok: failed.length === 0, attempted: validated.length, cleanedCount: cleaned.length, cleaned, failed };
  }

  async verifyPostCleanupIntact() {
    const raw = await this.listDevices();
    const currentIds = new Set();
    for (const item of raw) {
      const d = normalizeDevice(item ?? {});
      currentIds.add(d.nativeId);
      if (d.name) currentIds.add(d.name);
    }
    const missingPreExistingIds = Array.from(this.beforeNativeIds).filter((id) => !currentIds.has(id));
    const remainingOwnedIds = Array.from(this.ownedByNative.keys()).filter((id) => currentIds.has(id));
    return {
      ok: missingPreExistingIds.length === 0,
      preExistingCount: this.beforeCount,
      missingPreExistingIds,
      remainingOwnedIds,
      ownedStillTrackedCount: this.ownedByNative.size,
      cleanedCount: this.cleanedNativeIds.size,
    };
  }
}
