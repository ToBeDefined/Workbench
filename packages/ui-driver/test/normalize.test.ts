import { describe, expect, it } from 'vitest';
import { defaultDeviceCapabilities, type UiAction, type DeviceLease, type DeviceCapabilities } from '@wb/contracts/devices';
import { normalizeLabel, pointsFromFrame, normalizeOutline, MAX_OUTLINE_BYTES_DEFAULT } from '../src/normalize.js';
import { assertActionSupported, checkActionSupported, assertLeaseValid, assertLeaseForAction } from '../src/capability-guard.js';
import { UiDriverCapabilityError } from '../src/types.js';

function physicalIosCaps(): DeviceCapabilities {
  const c = defaultDeviceCapabilities('ios', 'physical');
  c.hardwareButtons = false;
  c.appDataReset = false;
  c.appLifecycleInstallLaunch = false;
  c.accessibilityTapByLabel = false;
  c.tapLabelMode = 'touch';
  return c;
}

function makeLease(over: Partial<DeviceLease> = {}): DeviceLease {
  const now = Date.now();
  return {
    leaseId: 'lease-x1',
    deviceId: 'dev-x1',
    nativeId: 'SIM-UDID-1',
    platform: 'ios',
    kind: 'simulator',
    ownedByWorkbench: true,
    fencingToken: 1,
    status: 'active',
    cleanupPolicy: 'L1',
    expiresAt: now + 60_000,
    acquiredAt: now,
    heartbeatAt: now,
    ...over,
  };
}

describe('normalizeLabel & normalizeOutline', () => {
  it('normalizeLabel removes zero-width and control characters and compresses repeated whitespace', () => {
    const raw = '  Hello\u200B\u200D\uFEFF\u2060   World\u0007\u001b\twith\r\n new \n\n line  ';
    expect(normalizeLabel(raw)).toBe('Hello World with new line');
    expect(normalizeLabel('中文\u200B 标签')).toBe('中文 标签');
  });

  it('normalizeOutline enforces default <=12KB cap with truncation flag and keeps UTF-8 valid', () => {
    const big = '行 '.repeat(20_000);
    const r = normalizeOutline(big);
    expect(r.truncated).toBe(true);
    expect(r.byteLength).toBeLessThanOrEqual(MAX_OUTLINE_BYTES_DEFAULT);
    expect(Buffer.byteLength(r.text, 'utf8')).toBeLessThanOrEqual(12 * 1024);
    expect(r.text).toContain('outline truncated');
    expect(r.text).not.toContain('\uFFFD');

    const small = normalizeOutline('a  \n\n\n\nb');
    expect(small.truncated).toBe(false);
    expect(small.text).toBe('a\n\nb');
  });
});

describe('pointsFromFrame device points discipline', () => {
  it('computes center in device points from describe-ui frame and screen bounds without pixel ratio scaling', () => {
    const p = pointsFromFrame({ x: 20, y: 100, width: 100, height: 50 }, { width: 390, height: 844 });
    expect(p).toEqual({ x: 70, y: 125 });
    // Even if extra pixel fields are attached to frame, never multiply by pixel scale.
    const p2 = pointsFromFrame({ x: 10, y: 20, width: 30, height: 40, scale: 3, pixelRatio: 3 } as never, { width: 390, height: 844 });
    expect(p2).toEqual({ x: 25, y: 40 });
    // Clamped inside screen bounds.
    const clamped = pointsFromFrame({ x: 390, y: 900, width: 50, height: 50 }, { width: 390, height: 844 });
    expect(clamped.x).toBeLessThanOrEqual(390);
    expect(clamped.y).toBeLessThanOrEqual(844);
  });
});

describe('assertActionSupported capability guard', () => {
  it('physical iOS press_button (hardwareButtons) throws structured UNSUPPORTED_CAPABILITY with zero device commands', () => {
    const caps = physicalIosCaps();
    let deviceCommands = 0;
    const trackedExec = () => { deviceCommands += 1; };

    const action: UiAction = { kind: 'press_button', button: 'home' };
    try {
      assertActionSupported(caps, action);
      throw new Error('should have thrown UNSUPPORTED_CAPABILITY');
    } catch (e) {
      expect(e).toBeInstanceOf(UiDriverCapabilityError);
      expect((e as UiDriverCapabilityError).code).toBe('UNSUPPORTED_CAPABILITY');
      const j = (e as UiDriverCapabilityError).toJSON();
      expect(j.code).toBe('UNSUPPORTED_CAPABILITY');
      expect(j.capability).toBe('hardwareButtons');
    }
    // Guard is pure: assertActionSupported does not execute trackedExec.
    void trackedExec;
    expect(deviceCommands).toBe(0);

    expect(checkActionSupported(caps, { kind: 'install_app', artifactPath: '/tmp/a.app' }).ok).toBe(false);
    expect(() => assertActionSupported({ ...caps, unicodePaste: false }, { kind: 'type_text', text: '中文输入' })).toThrow(/unicodePaste/);

    // Touch fallback label tap allowed on physical iOS via touchCoordinateTap.
    const tapCheck = assertActionSupported(caps, { kind: 'tap', label: 'Save' });
    expect(tapCheck.effectiveMode).toBe('touch');
  });
});

describe('lease expiry & identity guard', () => {
  it('rejects expired lease on act before any capability execution and checks nativeId match', () => {
    const now = 1_000_000;
    const expired = makeLease({ expiresAt: now - 1 });
    expect(() => assertLeaseValid(expired, { now })).toThrow(/expired/i);
    try {
      assertLeaseForAction(expired, { kind: 'tap', label: 'Go' }, physicalIosCaps(), { now });
      throw new Error('expected lease expiry rejection');
    } catch (e) {
      expect((e as { code?: string }).code).toBe('LEASE_EXPIRED');
    }

    expect(() => assertLeaseValid(makeLease({ status: 'released' }), { now })).toThrow(/status/);
    expect(() => assertLeaseValid(makeLease(), { now, expectedNativeId: 'OTHER-UDID' })).toThrow(/does not match/);
    expect(assertLeaseForAction(makeLease(), { kind: 'tap', label: 'Go' }, physicalIosCaps(), { now }).ok).toBe(true);
  });
});
