import type {
  UiDriver,
  UiAction,
  UiObservation,
  UiActionResult,
  UiAffordance,
  DeviceLease,
  DeviceTarget,
  DeviceCapabilities,
  DeviceCondition,
  ObserveOptions,
  ActOptions,
  UiCaptureKind,
  UiCaptureResult,
  UiDriverKind,
} from '@wb/contracts/devices';

export type {
  UiDriver,
  UiAction,
  UiObservation,
  UiActionResult,
  UiAffordance,
  DeviceLease,
  DeviceTarget,
  DeviceCapabilities,
  DeviceCondition,
  ObserveOptions,
  ActOptions,
  UiCaptureKind,
  UiCaptureResult,
  UiDriverKind,
};

export {
  UiActionSchema,
  UiObservationSchema,
  UiActionResultSchema,
  DeviceLeaseSchema,
  DeviceTargetSchema,
  requiredCapabilityForUiAction,
} from '@wb/contracts/devices';

export interface DriverExecResult {
  exitCode: number;
  stdout: string;
  stderr: string;
  timedOut?: boolean;
  signal?: string | null;
}

export type DriverExecFn = (
  argv: string[],
  opts?: { timeoutMs?: number; cwd?: string; input?: string },
) => Promise<DriverExecResult> | DriverExecResult;

export type UiDriverLease = DeviceLease;

export interface LeaseCheckOptions {
  expectedNativeId?: string;
  now?: number | (() => number);
  requireOwnedByWorkbench?: boolean;
  requireActiveStatus?: boolean;
}

export class UiDriverError extends Error {
  readonly code: string;
  readonly reasonCode: string;
  readonly details: Record<string, unknown>;
  constructor(code: string, message: string, details: Record<string, unknown> = {}) {
    super(message);
    this.name = 'UiDriverError';
    this.code = code;
    this.reasonCode = code;
    this.details = details;
  }

  toJSON(): Record<string, unknown> {
    return {
      name: this.name,
      code: this.code,
      reasonCode: this.reasonCode,
      message: this.message,
      ...this.details,
    };
  }
}

export class UiDriverCapabilityError extends UiDriverError {
  readonly capability: string;
  readonly actionKind: string;
  constructor(capability: string, actionKind: string, message?: string) {
    super('UNSUPPORTED_CAPABILITY', message ?? `Action '${actionKind}' requires unsupported device capability '${capability}'`, { capability, actionKind });
    this.name = 'UiDriverCapabilityError';
    this.capability = capability;
    this.actionKind = actionKind;
  }

  toJSON(): Record<string, unknown> {
    return {
      name: this.name,
      code: this.code,
      reasonCode: this.reasonCode,
      message: this.message,
      capability: this.capability,
      actionKind: this.actionKind,
    };
  }
}
