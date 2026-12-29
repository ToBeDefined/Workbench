import {
  defaultDeviceCapabilities,
  DeviceCapabilitiesSchema,
} from '@wb/contracts/devices';
import type { DevicePlatform, DeviceKind, DeviceCapabilities } from '@wb/contracts/devices';

export interface CapabilityOptions {
  tapLabelMode?: 'accessibility' | 'touch' | 'none';
  overrides?: Partial<DeviceCapabilities>;
}

export function computeDeviceCapabilities(platform: DevicePlatform, kind: DeviceKind, opts: CapabilityOptions = {}): DeviceCapabilities {
  const base = defaultDeviceCapabilities(platform, kind);
  if (kind === 'physical' && platform === 'ios') {
    base.hardwareButtons = false;
    base.appDataReset = false;
    base.appLifecycleInstallLaunch = false;
    base.networkConditionProfile = false;
    base.pushNotificationInject = false;
    base.locationSimulation = false;
    base.accessibilityTapByLabel = false;
    base.tapLabelMode = 'touch';
  }
  if (kind === 'physical' && platform === 'android') {
    base.appDataReset = false;
    base.networkConditionProfile = false;
    base.tapLabelMode = 'touch';
  }
  if (opts.tapLabelMode !== undefined) base.tapLabelMode = opts.tapLabelMode;
  if (opts.overrides) {
    for (const [k, v] of Object.entries(opts.overrides)) {
      if (v !== undefined) (base as unknown as Record<string, unknown>)[k] = v;
    }
  }
  return DeviceCapabilitiesSchema.parse(base);
}

export const DEVICE_CAPABILITY_MATRIX: Record<DevicePlatform, Partial<Record<DeviceKind, DeviceCapabilities>>> = {
  ios: {
    simulator: computeDeviceCapabilities('ios', 'simulator'),
    physical: computeDeviceCapabilities('ios', 'physical'),
  },
  android: {
    emulator: computeDeviceCapabilities('android', 'emulator'),
    physical: computeDeviceCapabilities('android', 'physical'),
  },
};
