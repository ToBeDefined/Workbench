import { describe, expect, it } from 'vitest';
import {
  DeviceCapabilitiesSchema,
  DeviceLeaseSchema,
  DeviceTargetSchema,
  UiActionSchema,
  UiObservationSchema,
  UiActionResultSchema,
  supportsDeviceCapability,
  requiredCapabilityForUiAction,
  matchesDeviceRequirement,
} from '../src/devices.js';
import { JobSpecSchema, JobResultSchema } from '../src/jobs.js';
import { WorkflowIRSchema } from '../src/workflow-ir.js';
import { ProjectProfileSchema, VerifyRunSpecSchema, GateEvidenceSchema } from '../src/verification.js';
import { verifyControlSpecs } from '../src/control/verify.js';

describe('M3 frozen verification/device/job/workflow contracts', () => {
  it('DeviceCapabilities defaults unknown and omitted operations to unsupported, ownedByWorkbench defaults false', () => {
    const caps = DeviceCapabilitiesSchema.parse({ screenshot: true });
    expect(caps.screenshot).toBe(true);
    expect(caps.hardwareButtons).toBe(false);
    expect(supportsDeviceCapability(caps, 'screenshot')).toBe(true);
    expect(supportsDeviceCapability(caps, 'teleport')).toBe(false);
    expect(supportsDeviceCapability(caps, 'hardwareButtons')).toBe(false);

    const target = DeviceTargetSchema.parse({
      id: 'dev-1',
      platform: 'ios',
      kind: 'simulator',
      nativeId: 'UDID-1',
      name: 'User iPhone',
      capabilities: { screenshot: true },
    });
    expect(target.ownedByWorkbench).toBe(false);
    expect(matchesDeviceRequirement(target, { platform: 'ios', requiredCapabilities: ['screenshot'], allowOwnedOnly: false })).toBe(true);

    const lease = DeviceLeaseSchema.parse({
      leaseId: 'dl-1',
      deviceId: 'dev-1',
      nativeId: 'UDID-1',
      platform: 'ios',
      kind: 'simulator',
      ownedByWorkbench: true,
      fencingToken: 1,
      expiresAt: 10_000,
    });
    expect(lease.status).toBe('active');
  });

  it('UiAction / UiObservation / UiActionResult enforce crash invariants and capability mapping', () => {
    const tap = UiActionSchema.parse({ kind: 'tap', label: '登录' });
    expect(requiredCapabilityForUiAction(tap)).toBe('accessibilityTapByLabel');
    expect(requiredCapabilityForUiAction(UiActionSchema.parse({ kind: 'press_button', button: 'home' }))).toBe('hardwareButtons');
    expect(requiredCapabilityForUiAction(UiActionSchema.parse({ kind: 'type_text', text: '中文' }))).toBe('unicodePaste');
    expect(() => UiActionSchema.parse({ kind: 'tap' })).toThrow();

    const obs = UiObservationSchema.parse({
      outline: 'Button 登录',
      affordances: [{ label: '登录', ref: '@1' }],
      screenshotArtifactId: 'art-1',
      screenPoints: { width: 393, height: 852 },
      changeInfo: { changed: true, generation: 2 },
    });
    expect(obs.screenPoints?.width).toBe(393);

    expect(UiActionResultSchema.parse({ verdict: 'confirmed' }).verdict).toBe('confirmed');
    expect(UiActionResultSchema.parse({ verdict: 'crash_detected', crashDetected: true }).crashDetected).toBe(true);
    expect(() => UiActionResultSchema.parse({ verdict: 'crash_detected', crashDetected: false })).toThrow();
    expect(() => UiActionResultSchema.parse({ verdict: 'crash_detected' })).toThrow();
    expect(() => UiActionResultSchema.parse({ verdict: 'confirmed', crashDetected: true })).toThrow();
  });

  it('JobSpec and JobResult round-trip large-log bounded summaries', () => {
    const spec = JobSpecSchema.parse({ kind: 'ios-build', argv: ['xcodebuild', '-version'], cwd: '/tmp/ws', timeoutMs: 60_000 });
    expect(spec.lane).toBe('normal');
    const res = JobResultSchema.parse({
      exitCode: 0,
      signal: null,
      timedOut: false,
      durationMs: 123,
      stdoutSha256: 'a'.repeat(64),
      stderrSha256: 'b'.repeat(64),
      stdoutBytes: 200_000_000,
      stderrBytes: 12,
      truncated: true,
      headTailSummary: 'tail...',
    });
    expect(res.stdoutBytes).toBe(200_000_000);
    expect(JobResultSchema.parse(JSON.parse(JSON.stringify(res)))).toEqual(res);
  });

  it('WorkflowIR covers all 8 node kinds with outcome edges and VerifyRunSpec / ProjectProfile validate', () => {
    const ir = WorkflowIRSchema.parse({
      schemaVersion: 1,
      entryNodeId: 'spec',
      nodes: [
        { id: 'spec', kind: 'agent_task', outcomes: ['planned', 'blocked'] },
        { id: 'fan', kind: 'fan_out', maxItems: 4, itemsFrom: 'units' },
        { id: 'join', kind: 'join', strategy: 'all', fanOutId: 'fan' },
        { id: 'build', kind: 'job', jobKind: 'ios-build', timeoutMs: 600_000 },
        { id: 'gate', kind: 'gate', choices: ['approve', 'reject'], onTimeout: 'fail', timeoutMs: 1000 },
        { id: 'sleep', kind: 'sleep', durationMs: 1000, onTimeout: 'fail' },
        { id: 'wait', kind: 'wait_event', eventType: 'ci_done', timeoutMs: 1000, onTimeout: 'fail' },
        { id: 'sub', kind: 'subgraph', subgraphId: 'child' },
      ],
      edges: [
        { from: 'spec', to: 'fan', on: 'planned' },
        { from: 'spec', to: 'gate', on: 'blocked' },
        { from: 'fan', to: 'join', on: '*' },
      ],
      limits: { maxCostUsd: 10, maxFanOutItems: 8 },
    });
    expect(ir.nodes).toHaveLength(8);
    expect(WorkflowIRSchema.safeParse({ schemaVersion: 1, nodes: [{ id: 'x', kind: 'unknown_kind' }] }).success).toBe(false);

    const prof = ProjectProfileSchema.parse({
      version: 1,
      ios: { enabled: true, scheme: 'App', bundleId: 'com.example.app' },
      verification: { accounts: { default: { secretRef: 'secret:wb/acct' } }, limits: { maxUiStepsPerScenario: 40 } },
      safety: { allowDeviceErase: 'wb_owned_only' },
    });
    expect(prof.safety?.allowDeviceErase).toBe('wb_owned_only');

    const vrs = VerifyRunSpecSchema.parse({ taskId: 't1', treeHash: 'abc123', platform: 'ios', gateIds: ['ios-build'] });
    expect(vrs.platform).toBe('ios');
    const ge = GateEvidenceSchema.parse({ id: 'e1', gateId: 'ios-build', treeHash: 'abc123', verdict: 'pass', createdAt: 1 });
    expect(ge.originalFailureSeen).toBe(false);
  });

  it('verifyControlSpecs exposes 7 scoped RPC methods keyed by name', () => {
    expect(Object.keys(verifyControlSpecs).sort()).toEqual([
      'device.lease',
      'device.list',
      'device.release',
      'evidence.list',
      'project.detect',
      'verify.start',
      'verify.status',
    ]);
    for (const [k, spec] of Object.entries(verifyControlSpecs)) {
      expect(spec.name).toBe(k);
      expect(spec.requiredScope.length).toBeGreaterThan(0);
    }
    expect(() => verifyControlSpecs['device.lease']!.request.parse({ requirement: { platform: 'ios' }, extra: 1 })).toThrow();
  });
});
