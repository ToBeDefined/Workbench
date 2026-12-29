import { z } from 'zod';
import type { ZodType } from 'zod';
import { UiActionSchema, DeviceConditionSchema, defaultDeviceCapabilities } from '@wb/contracts/devices';
import type { UiAction, UiObservation, DeviceLease, DeviceTarget } from '@wb/contracts/devices';
import type { ArtifactRef as EvidenceArtifactRef } from '@wb/contracts/evidence';
import { LOCAL_CONTROL_SCOPE, LOCAL_READ_SCOPE } from '@wb/contracts/policy';
import type { UiDriver } from './ports.js';
import { resolveUiDriverFromSource } from './ports.js';
import type { UiDriverSource } from './ports.js';

export const MOBILE_TOOL_NAMES = [
  'mobile_observe',
  'mobile_act',
  'mobile_wait_for',
  'mobile_screenshot',
  'mobile_conditions',
  'mobile_finish',
] as const;

export type MobileToolName = (typeof MOBILE_TOOL_NAMES)[number];

export const MAX_MOBILE_TOOL_TEXT_BYTES = 2 * 1024;

export interface MobileToolContentBlock {
  type: 'text';
  text: string;
}

export interface MobileToolResult {
  content: MobileToolContentBlock[];
  isError?: boolean | undefined;
  details?: Record<string, unknown> | undefined;
  artifacts?: EvidenceArtifactRef[] | undefined;
  structuredContent?: Record<string, unknown> | undefined;
}

export interface MobileToolCallContextLike {
  bindingContext?: {
    taskId?: string | undefined;
    workUnitId?: string | undefined;
    threadId?: string | undefined;
    bindingId?: string | undefined;
  } | undefined;
  signal?: AbortSignal | undefined;
}

export interface MobileToolDef {
  name: MobileToolName;
  description: string;
  inputSchema: ZodType<any>;
  requiredScopes: string[];
  destructive: boolean;
  roles: readonly ['verifier'];
  timeoutMs?: number | undefined;
  maxInlineBytes: number;
  handler(args: any, ctx?: MobileToolCallContextLike): Promise<MobileToolResult>;
  execute?(args: any, ctx?: MobileToolCallContextLike): Promise<MobileToolResult>;
}

export interface MobileToolSessionStep {
  step: number;
  action: string;
  verdict: string;
  summary: string;
}

export interface MobileToolSessionState {
  actionCount: number;
  noProgressStreak: number;
  crashed: boolean;
  finished: boolean;
  lastVerdict?: string | undefined;
  lastOutcome?: 'pass' | 'fail' | 'inconclusive' | undefined;
  steps: MobileToolSessionStep[];
}

export type MobileToolSet = MobileToolDef[] & { session: MobileToolSessionState };

export type MobileToolDriverResolver =
  | UiDriver
  | UiDriverSource
  | ((lease: DeviceLease, target: DeviceTarget) => UiDriver);

export interface MobileToolArtifactSink {
  putText?(text: string, opts?: { mimeType?: string }): Promise<{ sha256: string; sizeBytes?: number }> | { sha256: string; sizeBytes?: number };
  putArtifact?(ref: EvidenceArtifactRef, kind?: string): Promise<EvidenceArtifactRef> | EvidenceArtifactRef;
}

export interface CreateMobileToolsOptions {
  driverResolver: MobileToolDriverResolver;
  leaseProvider: (ctx?: MobileToolCallContextLike) => Promise<DeviceLease | null | undefined> | DeviceLease | null | undefined;
  artifactSink?: MobileToolArtifactSink | undefined;
  maxTextBytes?: number | undefined;
}

function fitUtf8(text: string, maxBytes: number): string {
  if (Buffer.byteLength(text, 'utf8') <= maxBytes) return text;
  const suffix = '\n...[truncated]';
  const suffixBytes = Buffer.byteLength(suffix, 'utf8');
  const budget = Math.max(0, maxBytes - suffixBytes);
  let lo = 0;
  let hi = text.length;
  while (lo < hi) {
    const mid = Math.ceil((lo + hi) / 2);
    if (Buffer.byteLength(text.slice(0, mid), 'utf8') <= budget) lo = mid;
    else hi = mid - 1;
  }
  return `${text.slice(0, lo)}${suffix}`;
}

function parseInputOrError<T>(schema: z.ZodType<T>, raw: unknown, maxBytes: number): { ok: true; data: T } | { ok: false; errorResult: MobileToolResult } {
  const r = schema.safeParse(raw);
  if (r.success) return { ok: true, data: r.data };
  const issue = r.error.issues[0];
  const where = issue ? `${issue.path.join('.') || '$'}: ${issue.message}` : 'schema mismatch';
  return {
    ok: false,
    errorResult: makeResult(`Input rejected by tool schema (${where}). Extra keys such as udid/serial/deviceId are forbidden.`, maxBytes, {
      isError: true,
      details: { code: 'INVALID_TOOL_INPUT' },
    }),
  };
}

function targetFromLease(lease: DeviceLease): DeviceTarget {
  const attached = (lease as unknown as { target?: DeviceTarget }).target;
  if (attached && typeof attached === 'object' && attached.capabilities) return attached;
  return {
    id: lease.deviceId,
    platform: lease.platform,
    kind: lease.kind,
    nativeId: lease.nativeId,
    name: lease.nativeId,
    osVersion: '',
    runtimeOrImage: '',
    modelIdentifier: '',
    ownedByWorkbench: lease.ownedByWorkbench,
    poolId: 'default',
    hostRunnerId: lease.runnerId ?? 'local',
    capabilities: defaultDeviceCapabilities(lease.platform, lease.kind),
    labels: {},
  };
}

function resolveDriver(opts: CreateMobileToolsOptions, lease: DeviceLease, target: DeviceTarget): UiDriver {
  const r = opts.driverResolver;
  if (typeof r === 'function') return (r as (l: DeviceLease, t: DeviceTarget) => UiDriver)(lease, target);
  return resolveUiDriverFromSource(r as UiDriverSource, target, lease.platform);
}

function toArtifactRef(input: unknown): EvidenceArtifactRef | undefined {
  if (!input || typeof input !== 'object') return undefined;
  const r = input as Record<string, unknown>;
  if (typeof r.sha256 !== 'string' || !/^[0-9a-f]{64}$/i.test(r.sha256)) return undefined;
  const out: EvidenceArtifactRef = {
    sha256: r.sha256.toLowerCase(),
    sizeBytes: typeof r.sizeBytes === 'number' && r.sizeBytes >= 0 ? Math.floor(r.sizeBytes) : 0,
  };
  if (typeof r.mediaType === 'string') out.mediaType = r.mediaType;
  if (typeof r.kind === 'string') out.kind = r.kind;
  if (typeof r.preview === 'string') out.preview = r.preview.slice(0, 4000);
  return out;
}

function makeResult(
  text: string,
  maxBytes: number,
  opts: { isError?: boolean; details?: Record<string, unknown>; artifacts?: EvidenceArtifactRef[]; structuredContent?: Record<string, unknown> } = {},
): MobileToolResult {
  const fitted = fitUtf8(text, maxBytes);
  const out: MobileToolResult = { content: [{ type: 'text', text: fitted }] };
  if (opts.isError !== undefined) out.isError = opts.isError;
  if (opts.details !== undefined) out.details = opts.details;
  if (opts.artifacts !== undefined && opts.artifacts.length > 0) out.artifacts = opts.artifacts;
  if (opts.structuredContent !== undefined) out.structuredContent = opts.structuredContent;
  return out;
}

function errText(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

function extractLabels(obs: UiObservation | undefined | null): string[] {
  if (!obs) return [];
  const out: string[] = [];
  for (const a of obs.affordances ?? []) {
    if (a.label) out.push(a.label);
  }
  return out;
}

function labelsSummaryLine(labels: string[]): string {
  const uniq = Array.from(new Set(labels)).slice(0, 40);
  return uniq.join(', ');
}

function diffText(before: UiObservation | undefined, after: UiObservation | undefined, action: UiAction, verdict: string, summary: string): string {
  const bLabels = new Set(extractLabels(before));
  const aLabels = new Set(extractLabels(after));
  const added = [...aLabels].filter((l) => !bLabels.has(l)).slice(0, 15);
  const removed = [...bLabels].filter((l) => !aLabels.has(l)).slice(0, 15);
  const change = after?.changeInfo?.diffSummary;
  const lines: string[] = [
    `${action.kind} verdict=${verdict}${summary ? ' — ' + summary : ''}`,
  ];
  if (change) lines.push(`change: ${change}`);
  if (added.length > 0) lines.push(`+ visible: ${labelsSummaryLine(added)}`);
  if (removed.length > 0) lines.push(`- gone: ${labelsSummaryLine(removed)}`);
  if (!change && added.length === 0 && removed.length === 0) {
    lines.push(`current labels: ${labelsSummaryLine([...aLabels]) || '(outline only)'}`);
  }
  return lines.join('\n');
}

const TOOL_ROLES = ['verifier'] as const;

export function createMobileTools(opts: CreateMobileToolsOptions): MobileToolSet {
  const maxText = opts.maxTextBytes ?? MAX_MOBILE_TOOL_TEXT_BYTES;
  const session: MobileToolSessionState = {
    actionCount: 0,
    noProgressStreak: 0,
    crashed: false,
    finished: false,
    steps: [],
  };

  async function withLease(
    ctx: MobileToolCallContextLike | undefined,
    fn: (lease: DeviceLease, driver: UiDriver, target: DeviceTarget) => Promise<MobileToolResult>,
  ): Promise<MobileToolResult> {
    let lease: DeviceLease | null | undefined;
    try {
      lease = await opts.leaseProvider(ctx);
    } catch (err) {
      return makeResult(`Lease provider failed: ${errText(err)}`, maxText, { isError: true, details: { code: 'LEASE_PROVIDER_ERROR' } });
    }
    if (!lease) {
      return makeResult('No active device lease is bound to this WorkUnit; refusing to touch any device.', maxText, {
        isError: true,
        details: { code: 'NO_DEVICE_LEASE' },
      });
    }
    if (lease.status && lease.status !== 'active') {
      return makeResult(`Bound device lease is not active (status=${lease.status}); refusing UI operation.`, maxText, {
        isError: true,
        details: { code: 'LEASE_NOT_ACTIVE' },
      });
    }
    if (lease.ownedByWorkbench !== true) {
      return makeResult('Bound lease device is not ownedByWorkbench; UI tool refuses to act on non-owned device.', maxText, {
        isError: true,
        details: { code: 'LEASE_NOT_OWNED' },
      });
    }
    const bc = ctx?.bindingContext;
    if (bc?.taskId && lease.taskId && bc.taskId !== lease.taskId) {
      return makeResult(`Lease binding mismatch: lease belongs to task ${lease.taskId}, caller task is ${bc.taskId}.`, maxText, {
        isError: true,
        details: { code: 'LEASE_TASK_MISMATCH' },
      });
    }
    if (bc?.workUnitId && lease.workUnitId && bc.workUnitId !== lease.workUnitId) {
      return makeResult(`Lease binding mismatch: lease belongs to workUnit ${lease.workUnitId}, caller workUnit is ${bc.workUnitId}.`, maxText, {
        isError: true,
        details: { code: 'LEASE_WORK_UNIT_MISMATCH' },
      });
    }
    try {
      const target = targetFromLease(lease);
      const driver = resolveDriver(opts, lease, target);
      return await fn(lease, driver, target);
    } catch (err) {
      return makeResult(`Mobile tool execution error: ${errText(err)}`, maxText, {
        isError: true,
        details: { code: 'MOBILE_TOOL_ERROR' },
      });
    }
  }

  const observeSchema = z
    .object({
      includeScreenshot: z.boolean().optional(),
      maxOutlineBytes: z.number().int().positive().max(64_000).optional(),
    })
    .strict();

  const actSchema = z
    .object({
      kind: z.enum(['tap', 'swipe', 'scroll', 'type_text', 'press_button', 'launch_app', 'terminate_app', 'install_app', 'wait']),
      label: z.string().optional(),
      ref: z.string().optional(),
      x: z.number().optional(),
      y: z.number().optional(),
      mode: z.enum(['accessibility', 'touch']).optional(),
      direction: z.enum(['up', 'down', 'left', 'right']).optional(),
      startX: z.number().optional(),
      startY: z.number().optional(),
      endX: z.number().optional(),
      endY: z.number().optional(),
      durationMs: z.number().int().positive().optional(),
      text: z.string().optional(),
      button: z.string().optional(),
      appId: z.string().optional(),
      bundleId: z.string().optional(),
      applicationId: z.string().optional(),
      args: z.array(z.string()).optional(),
      restart: z.boolean().optional(),
      artifactPath: z.string().optional(),
      sha256: z.string().optional(),
      absent: z.boolean().optional(),
      expect: z.string().optional(),
      expectGone: z.string().optional(),
      timeoutMs: z.number().int().positive().optional(),
    })
    .strict();

  const waitSchema = z
    .object({
      label: z.string().optional(),
      text: z.string().optional(),
      absent: z.boolean().optional(),
      timeoutMs: z.number().int().positive().max(120_000).optional(),
    })
    .strict();

  const screenshotSchema = z
    .object({
      reason: z.string().max(300).optional(),
    })
    .strict();

  const conditionsSchema = z
    .object({
      condition: DeviceConditionSchema.optional(),
    })
    .strict();

  const finishSchema = z
    .object({
      outcome: z.enum(['pass', 'fail', 'inconclusive']),
      summary: z.string().min(1).max(2000),
      findings: z
        .array(
          z
            .object({
              severity: z.string().min(1),
              message: z.string().min(1),
            })
            .strict(),
        )
        .optional(),
      unverifiedCriteria: z.array(z.string().min(1)).optional(),
    })
    .strict();

  function buildUiActionFromArgs(a: Record<string, unknown>): UiAction {
    const kind = a.kind as string;
    if (kind === 'tap') {
      const o: Record<string, unknown> = { kind: 'tap' };
      for (const k of ['label', 'ref', 'x', 'y', 'mode', 'expect', 'expectGone', 'timeoutMs'] as const) {
        if (a[k] !== undefined) o[k] = a[k];
      }
      return UiActionSchema.parse(o);
    }
    if (kind === 'swipe') {
      const o: Record<string, unknown> = { kind: 'swipe' };
      for (const k of ['direction', 'startX', 'startY', 'endX', 'endY', 'durationMs'] as const) {
        if (a[k] !== undefined) o[k] = a[k];
      }
      return UiActionSchema.parse(o);
    }
    if (kind === 'scroll') {
      const o: Record<string, unknown> = { kind: 'scroll', direction: a.direction ?? 'down' };
      for (const k of ['untilLabel', 'maxSwipes'] as const) {
        if (a[k] !== undefined) o[k] = a[k];
      }
      return UiActionSchema.parse(o);
    }
    if (kind === 'type_text') {
      const o: Record<string, unknown> = { kind: 'type_text', text: a.text ?? '' };
      if (a.label !== undefined) o.label = a.label;
      if (a.ref !== undefined) o.ref = a.ref;
      return UiActionSchema.parse(o);
    }
    if (kind === 'press_button') {
      return UiActionSchema.parse({ kind: 'press_button', button: a.button ?? '' });
    }
    if (kind === 'launch_app') {
      const o: Record<string, unknown> = { kind: 'launch_app' };
      for (const k of ['appId', 'bundleId', 'applicationId', 'args', 'restart', 'timeoutMs'] as const) {
        if (a[k] !== undefined) o[k] = a[k];
      }
      if (a.expect !== undefined) o.expectLabel = a.expect;
      return UiActionSchema.parse(o);
    }
    if (kind === 'terminate_app') {
      const o: Record<string, unknown> = { kind: 'terminate_app' };
      for (const k of ['appId', 'bundleId', 'applicationId'] as const) {
        if (a[k] !== undefined) o[k] = a[k];
      }
      return UiActionSchema.parse(o);
    }
    if (kind === 'install_app') {
      const o: Record<string, unknown> = { kind: 'install_app' };
      for (const k of ['artifactPath', 'sha256'] as const) {
        if (a[k] !== undefined) o[k] = a[k];
      }
      return UiActionSchema.parse(o);
    }
    const o: Record<string, unknown> = { kind: 'wait' };
    for (const k of ['label', 'text', 'absent', 'timeoutMs'] as const) {
      if (a[k] !== undefined) o[k] = a[k];
    }
    return UiActionSchema.parse(o);
  }

  const tools: MobileToolDef[] = [
    {
      name: 'mobile_observe',
      description: 'Observe the leased device UI outline and affordances (lease-bound; never accepts udid/serial parameters).',
      inputSchema: observeSchema,
      requiredScopes: [LOCAL_READ_SCOPE],
      destructive: false,
      roles: TOOL_ROLES,
      timeoutMs: 30_000,
      maxInlineBytes: 16_384,
      async handler(rawArgs, ctx) {
        const parsed = parseInputOrError(observeSchema, rawArgs, maxText);
        if (!parsed.ok) return parsed.errorResult;
        const args = parsed.data;
        return withLease(ctx, async (lease, driver) => {
          const obs = await driver.observe(lease, {
            includeScreenshot: args.includeScreenshot ?? false,
            maxOutlineBytes: Math.min(args.maxOutlineBytes ?? 1600, 1600),
          });
          const text = `${obs.outline}\n${obs.changeInfo?.diffSummary ? `diff: ${obs.changeInfo.diffSummary}\n` : ''}labels: ${labelsSummaryLine(extractLabels(obs))}`;
          return makeResult(text, maxText, {
            details: { affordanceCount: obs.affordances?.length ?? 0, truncated: obs.truncated ?? false, screenshotRef: obs.screenshotArtifactId ?? null },
          });
        });
      },
    },
    {
      name: 'mobile_act',
      description: 'Perform a UI action on the lease-bound device with optional expect/expectGone assertion; returns concise diff (<=2KB).',
      inputSchema: actSchema,
      requiredScopes: [LOCAL_CONTROL_SCOPE],
      destructive: false,
      roles: TOOL_ROLES,
      timeoutMs: 60_000,
      maxInlineBytes: 16_384,
      async handler(rawArgs, ctx) {
        const parsed = parseInputOrError(actSchema, rawArgs, maxText);
        if (!parsed.ok) return parsed.errorResult;
        const args = parsed.data;
        let action: UiAction;
        try {
          action = buildUiActionFromArgs(args as unknown as Record<string, unknown>);
        } catch (err) {
          return makeResult(`Invalid UI action parameters: ${errText(err)}`, maxText, { isError: true, details: { code: 'INVALID_ACTION' } });
        }
        return withLease(ctx, async (lease, driver) => {
          if (session.crashed) {
            return makeResult('App crash was already detected in this verification session. Do NOT continue UI actions; call mobile_finish with outcome="fail".', maxText, {
              isError: true,
              details: { code: 'CRASH_ALREADY_DETECTED' },
            });
          }
          let beforeObs: UiObservation | undefined;
          try {
            beforeObs = await driver.observe(lease, { includeScreenshot: false, maxOutlineBytes: 3000 });
          } catch {
            beforeObs = undefined;
          }

          const actOpts: { timeoutMs?: number; verify?: { expect?: string; expectGone?: string; timeoutMs?: number } } = {
            timeoutMs: args.timeoutMs ?? 15_000,
          };
          const wantExpect = args.expect ?? (action.kind === 'tap' ? action.expect : undefined);
          const wantGone = args.expectGone ?? (action.kind === 'tap' ? action.expectGone : undefined);
          if (wantExpect !== undefined || wantGone !== undefined) {
            actOpts.verify = { timeoutMs: args.timeoutMs ?? 10_000 };
            if (wantExpect !== undefined) actOpts.verify.expect = wantExpect;
            if (wantGone !== undefined) actOpts.verify.expectGone = wantGone;
          }

          const res = await driver.act(lease, action, actOpts);
          let afterObs: UiObservation | undefined = res.observation;
          if (!afterObs) {
            try { afterObs = await driver.observe(lease, { includeScreenshot: false, maxOutlineBytes: 3000 }); } catch { afterObs = undefined; }
          }

          session.actionCount += 1;
          const isCrash = res.verdict === 'crash_detected' || res.crashDetected === true;
          const isProgress = res.verdict === 'confirmed' || res.ok === true || res.changed === true;
          session.noProgressStreak = isCrash ? 0 : (isProgress ? 0 : session.noProgressStreak + 1);
          session.lastVerdict = res.verdict;
          session.steps.push({ step: session.actionCount, action: `${action.kind}${action.kind === 'tap' && action.label ? ':' + action.label : ''}`, verdict: String(res.verdict), summary: (res.summary ?? '').slice(0, 160) });
          if (session.steps.length > 120) session.steps.shift();

          let text = diffText(beforeObs, afterObs, action, res.verdict, res.summary ?? '');
          if (wantExpect && afterObs && !String(afterObs.outline).includes(wantExpect) && res.verdict !== 'confirmed') {
            text += `\nASSERTION EXPECT NOT CONFIRMED: expected "${wantExpect}"`;
          }

          if (isCrash) {
            session.crashed = true;
            text += '\nCRASH DETECTED: stop UI actions immediately and call mobile_finish(outcome="fail") with crash summary.';
            return makeResult(text, maxText, { isError: true, details: { verdict: res.verdict, crashDetected: true, noProgressStreak: session.noProgressStreak } });
          }
          if (session.noProgressStreak >= 3) {
            text += '\nNO PROGRESS (3 consecutive actions): stop retrying and call mobile_finish(outcome="inconclusive") with findings.';
          }
          return makeResult(text, maxText, {
            details: { verdict: res.verdict, crashDetected: false, changed: res.changed ?? null, noProgressStreak: session.noProgressStreak },
          });
        });
      },
    },
    {
      name: 'mobile_wait_for',
      description: 'Wait until a label or text appears (or disappears when absent=true) on the lease-bound device.',
      inputSchema: waitSchema,
      requiredScopes: [LOCAL_READ_SCOPE],
      destructive: false,
      roles: TOOL_ROLES,
      timeoutMs: 130_000,
      maxInlineBytes: 16_384,
      async handler(rawArgs, ctx) {
        const parsed = parseInputOrError(waitSchema, rawArgs, maxText);
        if (!parsed.ok) return parsed.errorResult;
        const args = parsed.data;
        if (!args.label && !args.text) {
          return makeResult('mobile_wait_for requires label or text.', maxText, { isError: true, details: { code: 'MISSING_TARGET' } });
        }
        const waitInput: Record<string, unknown> = { kind: 'wait', absent: args.absent ?? false, timeoutMs: args.timeoutMs ?? 10_000 };
        if (args.label !== undefined) waitInput.label = args.label;
        if (args.text !== undefined) waitInput.text = args.text;
        const action = UiActionSchema.parse(waitInput);
        return withLease(ctx, async (lease, driver) => {
          if (session.crashed) {
            return makeResult('Session already in crash state; call mobile_finish(outcome="fail").', maxText, { isError: true });
          }
          const res = await driver.act(lease, action, { timeoutMs: (args.timeoutMs ?? 10_000) + 5_000 });
          const ok = res.verdict === 'confirmed' || res.ok === true;
          const target = args.label ?? args.text ?? '';
          session.steps.push({ step: session.actionCount, action: `wait_for:${target}`, verdict: String(res.verdict), summary: (res.summary ?? '').slice(0, 160) });
          if (!ok && (args.absent ? false : res.verdict === 'sent_no_change')) {
            session.noProgressStreak += 1;
          } else if (ok) {
            session.noProgressStreak = 0;
          }
          const text = `wait_for ${args.absent ? 'absent' : 'present'} "${target}" -> ${ok ? 'satisfied' : 'NOT satisfied'} (${res.verdict}) ${res.summary ?? ''}`;
          return makeResult(text, maxText, { isError: !ok, details: { satisfied: ok, verdict: res.verdict, noProgressStreak: session.noProgressStreak } });
        });
      },
    },
    {
      name: 'mobile_screenshot',
      description: 'Capture a screenshot of the lease-bound device and return an ArtifactRef (no inline base64 in text).',
      inputSchema: screenshotSchema,
      requiredScopes: [LOCAL_READ_SCOPE],
      destructive: false,
      roles: TOOL_ROLES,
      timeoutMs: 30_000,
      maxInlineBytes: 16_384,
      async handler(rawArgs, ctx) {
        const parsed = parseInputOrError(screenshotSchema, rawArgs, maxText);
        if (!parsed.ok) return parsed.errorResult;
        return withLease(ctx, async (lease, driver) => {
          const rawRef = await driver.capture(lease, 'screenshot', { timeoutMs: 20_000 });
          let ref = toArtifactRef(rawRef);
          if (ref && opts.artifactSink?.putArtifact) {
            ref = await opts.artifactSink.putArtifact(ref, 'screenshot');
          }
          if (!ref) {
            return makeResult('Driver screenshot capture returned invalid ArtifactRef.', maxText, { isError: true });
          }
          return makeResult(`Screenshot captured sha256=${ref.sha256} sizeBytes=${ref.sizeBytes}${rawArgs && typeof rawArgs === 'object' && typeof (rawArgs as { reason?: unknown }).reason === 'string' ? ` reason=${(rawArgs as { reason: string }).reason}` : ''}`, maxText, {
            artifacts: [ref],
            details: { sha256: ref.sha256, sizeBytes: ref.sizeBytes },
          });
        });
      },
    },
    {
      name: 'mobile_conditions',
      description: 'Set an environment condition (network/location/appearance/etc.) on the lease-bound device via device conditions.',
      inputSchema: conditionsSchema,
      requiredScopes: [LOCAL_CONTROL_SCOPE],
      destructive: false,
      roles: TOOL_ROLES,
      timeoutMs: 30_000,
      maxInlineBytes: 16_384,
      async handler(rawArgs, ctx) {
        const parsed = parseInputOrError(conditionsSchema, rawArgs, maxText);
        if (!parsed.ok) return parsed.errorResult;
        const args = parsed.data;
        if (!args.condition) {
          return makeResult('mobile_conditions requires condition object (kind + parameters).', maxText, { isError: true, details: { code: 'MISSING_CONDITION' } });
        }
        return withLease(ctx, async (lease, driver) => {
          if (!driver.setCondition) {
            return makeResult(`Driver kind=${driver.kind} does not support setCondition.`, maxText, { isError: true, details: { code: 'UNSUPPORTED_CAPABILITY' } });
          }
          await driver.setCondition(lease, args.condition!, { timeoutMs: 20_000 });
          return makeResult(`Condition applied: ${args.condition!.kind}`, maxText, { details: { conditionKind: args.condition!.kind } });
        });
      },
    },
    {
      name: 'mobile_finish',
      description: 'Finish UI verification with structured verdict (pass/fail/inconclusive), summary and findings; crash/stagnation guardrails enforced.',
      inputSchema: finishSchema,
      requiredScopes: [LOCAL_CONTROL_SCOPE],
      destructive: false,
      roles: TOOL_ROLES,
      timeoutMs: 15_000,
      maxInlineBytes: 16_384,
      async handler(rawArgs, _ctx) {
        const parsed = parseInputOrError(finishSchema, rawArgs, maxText);
        if (!parsed.ok) return parsed.errorResult;
        const args = parsed.data;
        let effective: 'pass' | 'fail' | 'inconclusive' = args.outcome;
        const notes: string[] = [];
        if (session.crashed && effective === 'pass') {
          effective = 'fail';
          notes.push('coerced pass->fail because app crash_detected was observed');
        }
        if (session.noProgressStreak >= 3 && effective === 'pass') {
          effective = 'inconclusive';
          notes.push('coerced pass->inconclusive because 3 consecutive no-progress actions were observed');
        }
        if (effective === 'pass' && args.unverifiedCriteria && args.unverifiedCriteria.length > 0) {
          effective = 'inconclusive';
          notes.push(`coerced pass->inconclusive because unverifiedCriteria not empty (${args.unverifiedCriteria.length})`);
        }

        session.finished = true;
        session.lastOutcome = effective;
        const findingsCount = args.findings?.length ?? 0;
        const unverifiedCount = args.unverifiedCriteria?.length ?? 0;
        const text = [
          `mobile_finish outcome=${effective} (requested=${args.outcome})`,
          args.summary,
          `steps=${session.actionCount} crashes=${session.crashed ? 1 : 0} noProgressStreak=${session.noProgressStreak} findings=${findingsCount} unverified=${unverifiedCount}`,
          notes.length > 0 ? `notes: ${notes.join('; ')}` : '',
        ]
          .filter(Boolean)
          .join('\n');

        return makeResult(text, maxText, {
          structuredContent: {
            outcome: effective,
            requestedOutcome: args.outcome,
            summary: args.summary,
            findings: args.findings ?? [],
            unverifiedCriteria: args.unverifiedCriteria ?? [],
            steps: session.actionCount,
          },
          details: { outcome: effective, crashed: session.crashed, noProgressStreak: session.noProgressStreak },
        });
      },
    },
  ];

  for (const t of tools) {
    t.execute = t.handler;
  }

  const out = tools as MobileToolSet;
  out.session = session;
  return out;
}

export interface RegisterCapable {
  register(def: MobileToolDef, opts?: { override?: boolean }): void;
}

export function registerMobileTools(
  target: RegisterCapable | { registry?: RegisterCapable; tools?: RegisterCapable; registerTool?: (def: MobileToolDef) => void },
  toolsOrOptions: MobileToolDef[] | CreateMobileToolsOptions,
): MobileToolDef[] {
  const tools = Array.isArray(toolsOrOptions) ? toolsOrOptions : createMobileTools(toolsOrOptions);
  const t = target as Record<string, unknown>;
  if (typeof t.register === 'function') {
    const reg = target as RegisterCapable;
    for (const def of tools) reg.register(def);
  } else if (t.registry && typeof (t.registry as RegisterCapable).register === 'function') {
    for (const def of tools) (t.registry as RegisterCapable).register(def);
  } else if (t.tools && typeof (t.tools as RegisterCapable).register === 'function') {
    for (const def of tools) (t.tools as RegisterCapable).register(def);
  } else if (typeof t.registerTool === 'function') {
    for (const def of tools) (t.registerTool as (d: MobileToolDef) => void).call(target, def);
  } else {
    throw new Error('registerMobileTools target does not expose register/registerTool method');
  }
  return tools;
}
