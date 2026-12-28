import { z } from 'zod';
import { ArtifactRefSchema } from './evidence.js';

export const DevicePlatformSchema = z.enum(['ios', 'android']);
export type DevicePlatform = z.infer<typeof DevicePlatformSchema>;

export const DeviceKindSchema = z.enum(['simulator', 'emulator', 'physical']);
export type DeviceKind = z.infer<typeof DeviceKindSchema>;

export const DEVICE_CAPABILITY_FLAGS = [
  'accessibilityTapByLabel',
  'touchCoordinateTap',
  'hardwareButtons',
  'asciiType',
  'unicodePaste',
  'appLifecycleInstallLaunch',
  'appDataReset',
  'networkConditionProfile',
  'locationSimulation',
  'pushNotificationInject',
  'uiHierarchyRead',
  'screenshot',
  'videoRecord',
] as const;

export type DeviceCapabilityFlag = (typeof DEVICE_CAPABILITY_FLAGS)[number];

const capabilityShape = Object.fromEntries(
  DEVICE_CAPABILITY_FLAGS.map((flag) => [flag, z.boolean().default(false)])
) as Record<DeviceCapabilityFlag, z.ZodDefault<z.ZodBoolean>>;

export const DeviceCapabilitiesSchema = z
  .object({
    ...capabilityShape,
    tapLabelMode: z.enum(['accessibility', 'touch', 'none']).optional(),
  })
  .strict();

export type DeviceCapabilities = z.infer<typeof DeviceCapabilitiesSchema>;

export function supportsDeviceCapability(
  capabilities: Partial<Record<string, unknown>> | null | undefined,
  operation: string
): boolean {
  if (!capabilities || typeof operation !== 'string') return false;
  if (!(DEVICE_CAPABILITY_FLAGS as readonly string[]).includes(operation)) return false;
  return capabilities[operation] === true;
}

export function defaultDeviceCapabilities(platform: DevicePlatform, kind: DeviceKind): DeviceCapabilities {
  const base: DeviceCapabilities = {
    accessibilityTapByLabel: true,
    touchCoordinateTap: true,
    hardwareButtons: true,
    asciiType: true,
    unicodePaste: true,
    appLifecycleInstallLaunch: true,
    appDataReset: true,
    networkConditionProfile: platform === 'ios',
    locationSimulation: true,
    pushNotificationInject: true,
    uiHierarchyRead: true,
    screenshot: true,
    videoRecord: true,
    tapLabelMode: 'accessibility',
  };
  if (platform === 'android') {
    base.networkConditionProfile = false;
    base.pushNotificationInject = false;
  }
  if (kind === 'physical') {
    base.hardwareButtons = platform === 'android';
    base.appDataReset = false;
    base.networkConditionProfile = false;
    base.locationSimulation = false;
    base.pushNotificationInject = false;
    base.tapLabelMode = 'touch';
  }
  return base;
}

export const DeviceTargetStateSchema = z.enum(['clean', 'dirty', 'quarantined', 'offline']);
export type DeviceTargetState = z.infer<typeof DeviceTargetStateSchema>;

export const DeviceTargetSchema = z
  .object({
    id: z.string().min(1),
    platform: DevicePlatformSchema,
    kind: DeviceKindSchema,
    nativeId: z.string().min(1),
    name: z.string().min(1),
    osVersion: z.string().default(''),
    runtimeOrImage: z.string().default(''),
    modelIdentifier: z.string().default(''),
    ownedByWorkbench: z.boolean().default(false),
    poolId: z.string().default('default'),
    hostRunnerId: z.string().default('local'),
    capabilities: DeviceCapabilitiesSchema,
    labels: z.record(z.string(), z.string()).default({}),
    state: DeviceTargetStateSchema.optional(),
  })
  .strict();

export type DeviceTarget = z.infer<typeof DeviceTargetSchema>;

export const DeviceRequirementSchema = z
  .object({
    platform: DevicePlatformSchema.optional(),
    kinds: z.array(DeviceKindSchema).optional(),
    poolId: z.string().min(1).optional(),
    modelIdentifier: z.string().min(1).optional(),
    minOsVersion: z.string().min(1).optional(),
    labels: z.record(z.string(), z.string()).optional(),
    requiredCapabilities: z.array(z.string().min(1)).default([]),
    allowOwnedOnly: z.boolean().default(true),
  })
  .strict();

export type DeviceRequirement = z.infer<typeof DeviceRequirementSchema>;

export function matchesDeviceRequirement(target: DeviceTarget, requirement: DeviceRequirement): boolean {
  if (requirement.platform !== undefined && target.platform !== requirement.platform) return false;
  if (requirement.kinds && !requirement.kinds.includes(target.kind)) return false;
  if (requirement.poolId !== undefined && target.poolId !== requirement.poolId) return false;
  if (requirement.modelIdentifier !== undefined && target.modelIdentifier !== requirement.modelIdentifier) return false;
  if (requirement.allowOwnedOnly && !target.ownedByWorkbench) return false;
  for (const cap of requirement.requiredCapabilities) {
    if (!supportsDeviceCapability(target.capabilities, cap)) return false;
  }
  for (const [k, v] of Object.entries(requirement.labels ?? {})) {
    if (target.labels[k] !== v) return false;
  }
  return true;
}

export const DeviceLeaseStatusSchema = z.enum(['active', 'releasing', 'released', 'expired']);
export type DeviceLeaseStatus = z.infer<typeof DeviceLeaseStatusSchema>;

export const DeviceLeaseSchema = z
  .object({
    leaseId: z.string().min(1),
    deviceId: z.string().min(1),
    runnerId: z.string().min(1).optional(),
    nativeId: z.string().min(1),
    platform: DevicePlatformSchema,
    kind: DeviceKindSchema,
    ownedByWorkbench: z.boolean(),
    fencingToken: z.number().int().nonnegative(),
    status: DeviceLeaseStatusSchema.default('active'),
    cleanupPolicy: z.string().min(1).default('L1'),
    acquiredAt: z.number().int().nonnegative().optional(),
    heartbeatAt: z.number().int().nonnegative().optional(),
    expiresAt: z.number().int().nonnegative(),
    taskId: z.string().min(1).optional(),
    runId: z.string().min(1).optional(),
    workUnitId: z.string().min(1).optional(),
    attemptId: z.string().min(1).optional(),
  })
  .strict();

export type DeviceLease = z.infer<typeof DeviceLeaseSchema>;

export const DeviceConditionSchema = z
  .object({
    kind: z.enum([
      'network',
      'location',
      'defaults',
      'privacy',
      'appearance',
      'locale',
      'motion',
      'camera',
      'status_bar',
      'push',
    ]),
    network: z.string().optional(),
    location: z.object({ latitude: z.number(), longitude: z.number() }).strict().optional(),
    defaults: z.object({ domain: z.string().min(1), key: z.string().min(1), value: z.unknown() }).strict().optional(),
    value: z.unknown().optional(),
  })
  .strict();

export type DeviceCondition = z.infer<typeof DeviceConditionSchema>;

export const UiActionVerdictSchema = z.enum([
  'confirmed',
  'sent_no_change',
  'not_settled',
  'result_unknown',
  'crash_detected',
]);
export type UiActionVerdict = z.infer<typeof UiActionVerdictSchema>;

export const UiAffordanceSchema = z
  .object({
    label: z.string(),
    names: z.array(z.string()).optional(),
    role: z.string().optional(),
    ref: z.string().optional(),
    disabled: z.boolean().optional(),
    value: z.string().optional(),
    frame: z
      .object({ x: z.number(), y: z.number(), width: z.number(), height: z.number() })
      .strict()
      .optional(),
  })
  .strict();

export type UiAffordance = z.infer<typeof UiAffordanceSchema>;

export const UiObservationSchema = z
  .object({
    outline: z.string(),
    affordances: z.array(UiAffordanceSchema).default([]),
    screenshotArtifactId: z.string().min(1).optional(),
    screenPoints: z.object({ width: z.number().positive(), height: z.number().positive() }).strict().optional(),
    changeInfo: z
      .object({
        changed: z.boolean().optional(),
        diffSummary: z.string().optional(),
        generation: z.number().int().nonnegative().optional(),
        wholeNewScreen: z.boolean().optional(),
      })
      .strict()
      .optional(),
    outlineToken: z.string().optional(),
    truncated: z.boolean().optional(),
    capturedAt: z.number().int().nonnegative().optional(),
  })
  .strict();

export type UiObservation = z.infer<typeof UiObservationSchema>;

export const UiActionSchema = z.discriminatedUnion('kind', [
  z
    .object({
      kind: z.literal('tap'),
      label: z.string().min(1).optional(),
      ref: z.string().min(1).optional(),
      x: z.number().optional(),
      y: z.number().optional(),
      mode: z.enum(['accessibility', 'touch']).optional(),
      expect: z.string().optional(),
      expectGone: z.string().optional(),
      timeoutMs: z.number().int().positive().optional(),
    })
    .strict()
    .superRefine((v, ctx) => {
      const hasPoint = v.x !== undefined && v.y !== undefined;
      if (!v.label && !v.ref && !hasPoint) {
        ctx.addIssue({ code: 'custom', message: 'tap requires label, ref, or x+y', path: ['label'] });
      }
    }),
  z
    .object({
      kind: z.literal('swipe'),
      direction: z.enum(['up', 'down', 'left', 'right']).optional(),
      startX: z.number().optional(),
      startY: z.number().optional(),
      endX: z.number().optional(),
      endY: z.number().optional(),
      durationMs: z.number().int().positive().optional(),
    })
    .strict(),
  z
    .object({
      kind: z.literal('scroll'),
      direction: z.enum(['up', 'down', 'left', 'right']),
      untilLabel: z.string().optional(),
      maxSwipes: z.number().int().positive().optional(),
    })
    .strict(),
  z
    .object({
      kind: z.literal('type_text'),
      text: z.string().min(1),
      label: z.string().optional(),
      ref: z.string().optional(),
    })
    .strict(),
  z
    .object({
      kind: z.literal('press_button'),
      button: z.string().min(1),
    })
    .strict(),
  z
    .object({
      kind: z.literal('launch_app'),
      appId: z.string().min(1).optional(),
      bundleId: z.string().min(1).optional(),
      applicationId: z.string().min(1).optional(),
      args: z.array(z.string()).optional(),
      restart: z.boolean().optional(),
      expectLabel: z.string().optional(),
      timeoutMs: z.number().int().positive().optional(),
    })
    .strict(),
  z
    .object({
      kind: z.literal('terminate_app'),
      appId: z.string().min(1).optional(),
      bundleId: z.string().min(1).optional(),
      applicationId: z.string().min(1).optional(),
    })
    .strict(),
  z
    .object({
      kind: z.literal('install_app'),
      artifactPath: z.string().min(1).optional(),
      artifactId: z.string().min(1).optional(),
      sha256: z.string().min(1).optional(),
    })
    .strict(),
  z
    .object({
      kind: z.literal('wait'),
      label: z.string().optional(),
      text: z.string().optional(),
      absent: z.boolean().optional(),
      timeoutMs: z.number().int().positive().optional(),
    })
    .strict(),
]);

export type UiAction = z.infer<typeof UiActionSchema>;

export function requiredCapabilityForUiAction(action: UiAction): DeviceCapabilityFlag {
  switch (action.kind) {
    case 'tap':
      if (action.mode === 'touch' || (!action.label && !action.ref)) return 'touchCoordinateTap';
      return 'accessibilityTapByLabel';
    case 'swipe':
    case 'scroll':
      return 'touchCoordinateTap';
    case 'type_text':
      return /^[\x20-\x7e\n\r\t]+$/.test(action.text) ? 'asciiType' : 'unicodePaste';
    case 'press_button':
      return 'hardwareButtons';
    case 'launch_app':
    case 'terminate_app':
    case 'install_app':
      return 'appLifecycleInstallLaunch';
    case 'wait':
      return 'uiHierarchyRead';
  }
}

export const UiActionResultSchema = z
  .object({
    verdict: UiActionVerdictSchema,
    ok: z.boolean().optional(),
    changed: z.boolean().optional(),
    used: z.enum(['accessibility', 'touch', 'paste', 'type']).optional(),
    summary: z.string().max(8192).default(''),
    hint: z.string().optional(),
    visibleNames: z.array(z.string()).optional(),
    crashDetected: z.boolean().default(false),
    crashArtifactId: z.string().min(1).optional(),
    screenshotArtifactId: z.string().min(1).optional(),
    observation: UiObservationSchema.optional(),
    durationMs: z.number().nonnegative().optional(),
    staleRef: z.boolean().optional(),
  })
  .strict()
  .superRefine((v, ctx) => {
    if (v.verdict === 'crash_detected' && v.crashDetected !== true) {
      ctx.addIssue({ code: 'custom', message: 'crash_detected verdict requires crashDetected=true', path: ['crashDetected'] });
    }
    if (v.verdict === 'confirmed' && v.crashDetected === true) {
      ctx.addIssue({ code: 'custom', message: "verdict='confirmed' cannot have crashDetected=true", path: ['verdict'] });
    }
  });

export type UiActionResult = z.infer<typeof UiActionResultSchema>;

export const ObserveOptionsSchema = z
  .object({
    includeScreenshot: z.boolean().optional(),
    maxOutlineBytes: z.number().int().positive().optional(),
    deepRead: z.boolean().optional(),
    timeoutMs: z.number().int().positive().optional(),
  })
  .strict();

export type ObserveOptions = z.infer<typeof ObserveOptionsSchema>;

export interface ActOptions {
  verify?: { expect?: string; expectGone?: string; timeoutMs?: number };
  timeoutMs?: number;
  signal?: AbortSignal;
}

export const UiDriverKindSchema = z.enum(['baguette', 'sim-use', 'maestro']);
export type UiDriverKind = z.infer<typeof UiDriverKindSchema>;

export const UiCaptureKindSchema = z.enum(['screenshot', 'video_start', 'video_stop', 'logs']);
export type UiCaptureKind = z.infer<typeof UiCaptureKindSchema>;

export const UiCaptureResultSchema = ArtifactRefSchema;
export type UiCaptureResult = z.infer<typeof UiCaptureResultSchema>;

export interface UiDriver {
  readonly kind: UiDriverKind;
  supports(target: DeviceTarget): boolean;
  observe(deviceLease: DeviceLease, opts?: ObserveOptions): Promise<UiObservation>;
  act(deviceLease: DeviceLease, action: UiAction, opts?: ActOptions): Promise<UiActionResult>;
  capture(deviceLease: DeviceLease, kind: UiCaptureKind, opts?: { timeoutMs?: number }): Promise<UiCaptureResult>;
  setCondition?(
    deviceLease: DeviceLease,
    condition: DeviceCondition,
    opts?: { timeoutMs?: number }
  ): Promise<void | { requiresRelaunch?: boolean }>;
}
