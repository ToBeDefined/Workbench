import { requiredCapabilityForUiAction, supportsDeviceCapability } from '@wb/contracts/devices';
import type { UiAction, DeviceCapabilities } from '@wb/contracts/devices';
import { UiDriverError, UiDriverCapabilityError } from './types.js';
import type { DeviceLease, LeaseCheckOptions } from './types.js';

export function checkActionSupported(
  capabilities: Partial<DeviceCapabilities> | null | undefined,
  action: UiAction,
): { ok: boolean; capability: string; effectiveMode?: 'accessibility' | 'touch' | 'paste' | 'type'; reason?: string } {
  if (!capabilities || typeof capabilities !== 'object') {
    return { ok: false, capability: 'unknown', reason: 'device capabilities missing' };
  }
  const required = requiredCapabilityForUiAction(action);

  if (action.kind === 'tap') {
    const labelOrRef = Boolean(action.label || action.ref);
    if (labelOrRef && action.mode !== 'touch') {
      if (capabilities.tapLabelMode === 'touch' && capabilities.touchCoordinateTap === true) {
        return { ok: true, capability: 'touchCoordinateTap', effectiveMode: 'touch' };
      }
      if (supportsDeviceCapability(capabilities, 'accessibilityTapByLabel')) {
        return { ok: true, capability: required, effectiveMode: 'accessibility' };
      }
      if (capabilities.touchCoordinateTap === true && capabilities.tapLabelMode !== 'none') {
        return { ok: true, capability: 'touchCoordinateTap', effectiveMode: 'touch' };
      }
      return { ok: false, capability: 'accessibilityTapByLabel', reason: 'label/ref tap requires accessibilityTapByLabel or touchCoordinateTap fallback' };
    }
    const okTouch = supportsDeviceCapability(capabilities, 'touchCoordinateTap');
    return okTouch
      ? { ok: true, capability: 'touchCoordinateTap', effectiveMode: 'touch' }
      : { ok: false, capability: 'touchCoordinateTap', reason: 'touchCoordinateTap unsupported' };
  }

  if (required === 'asciiType' && !supportsDeviceCapability(capabilities, 'asciiType')) {
    if (supportsDeviceCapability(capabilities, 'unicodePaste')) {
      return { ok: true, capability: 'unicodePaste', effectiveMode: 'paste' };
    }
    return { ok: false, capability: 'asciiType', reason: 'asciiType unsupported and unicodePaste fallback unavailable' };
  }

  if (!supportsDeviceCapability(capabilities, required)) {
    return { ok: false, capability: required, reason: `device capability '${required}' is false or missing` };
  }

  let effectiveMode: 'accessibility' | 'touch' | 'paste' | 'type' | undefined;
  if (action.kind === 'type_text') effectiveMode = required === 'asciiType' ? 'type' : 'paste';
  return { ok: true, capability: required, ...(effectiveMode !== undefined ? { effectiveMode } : {}) };
}

export function assertActionSupported(
  capabilities: Partial<DeviceCapabilities> | null | undefined,
  action: UiAction,
): { ok: true; capability: string; effectiveMode?: 'accessibility' | 'touch' | 'paste' | 'type' } {
  const r = checkActionSupported(capabilities, action);
  if (!r.ok) {
    throw new UiDriverCapabilityError(r.capability, action.kind, `${r.reason} (action kind='${action.kind}')`);
  }
  return { ok: true, capability: r.capability, ...(r.effectiveMode !== undefined ? { effectiveMode: r.effectiveMode } : {}) };
}

function resolveNow(now?: number | (() => number)): number {
  if (typeof now === 'function') return now();
  if (typeof now === 'number') return now;
  return Date.now();
}

export function assertLeaseValid(lease: DeviceLease, opts: LeaseCheckOptions = {}): { ok: true; now: number } {
  if (!lease || typeof lease !== 'object') {
    throw new UiDriverError('INVALID_LEASE', 'device lease must be an object');
  }
  if (typeof lease.nativeId !== 'string' || lease.nativeId.trim() === '') {
    throw new UiDriverError('INVALID_LEASE', 'device lease must carry non-empty nativeId');
  }
  if (typeof lease.fencingToken !== 'number' || !Number.isFinite(lease.fencingToken)) {
    throw new UiDriverError('INVALID_LEASE', 'device lease must carry numeric fencingToken');
  }
  if (typeof lease.expiresAt !== 'number' || !Number.isFinite(lease.expiresAt)) {
    throw new UiDriverError('LEASE_INVALID_EXPIRY', 'device lease must carry numeric expiresAt');
  }
  const now = resolveNow(opts.now);
  const status = lease.status ?? 'active';
  if (status === 'expired') {
    throw new UiDriverError('LEASE_EXPIRED', `device lease ${lease.leaseId} has status 'expired'`, { leaseId: lease.leaseId });
  }
  if (opts.requireActiveStatus !== false && status !== 'active') {
    throw new UiDriverError('LEASE_NOT_ACTIVE', `device lease ${lease.leaseId} status is '${status}', expected 'active'`, { leaseId: lease.leaseId, status });
  }
  if (now >= lease.expiresAt) {
    throw new UiDriverError('LEASE_EXPIRED', `device lease ${lease.leaseId} expired at ${lease.expiresAt} (now ${now})`, { leaseId: lease.leaseId, expiresAt: lease.expiresAt, now });
  }
  if (opts.expectedNativeId !== undefined && lease.nativeId !== opts.expectedNativeId) {
    throw new UiDriverError('LEASE_DEVICE_MISMATCH', `lease nativeId '${lease.nativeId}' does not match target '${opts.expectedNativeId}'`, { leaseId: lease.leaseId });
  }
  if (opts.requireOwnedByWorkbench && lease.ownedByWorkbench !== true) {
    throw new UiDriverError('LEASE_NOT_WB_OWNED', `lease ${lease.leaseId} is not on a Workbench-owned device`);
  }
  return { ok: true, now };
}

export function assertLeaseForAction(
  lease: DeviceLease,
  action: UiAction,
  capabilities?: Partial<DeviceCapabilities>,
  opts: LeaseCheckOptions = {},
): { ok: true; capability?: string; effectiveMode?: 'accessibility' | 'touch' | 'paste' | 'type' } {
  assertLeaseValid(lease, opts);
  if (capabilities) {
    const r = assertActionSupported(capabilities, action);
    return { ok: true, capability: r.capability, ...(r.effectiveMode !== undefined ? { effectiveMode: r.effectiveMode } : {}) };
  }
  return { ok: true };
}

export function checkLeaseExpired(lease: DeviceLease, now = Date.now()): boolean {
  return !lease || typeof lease.expiresAt !== 'number' || now >= lease.expiresAt || lease.status === 'expired';
}
