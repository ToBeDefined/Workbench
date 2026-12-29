import { describe, it, expect } from 'vitest';
import crypto from 'node:crypto';
import type { DeviceLease, UiAction, UiDriver, UiObservation, DeviceCondition, UiActionResult } from '@wb/contracts/devices';
import { createMobileTools, registerMobileTools, MOBILE_TOOL_NAMES, MAX_MOBILE_TOOL_TEXT_BYTES } from '../src/ui-tools.js';
import type { MobileToolResult, MobileToolSet } from '../src/ui-tools.js';
import { loadUiVerifierProfile, buildUiVerifierSystemPrompt, UiVerifierProfileSchema } from '../src/ui-agent-profile.js';
import { buildEvidencePackHtml, EVIDENCE_PACK_CSP } from '../src/evidence-pack.js';
import type { EvidencePackEvidenceItem } from '../src/evidence-pack.js';

function makeLease(overrides: Partial<DeviceLease> = {}): DeviceLease {
  return {
    leaseId: 'lease-bound-1',
    deviceId: 'dev-bound-1',
    nativeId: 'REAL-LEASE-UDID-001',
    platform: 'ios',
    kind: 'simulator',
    ownedByWorkbench: true,
    fencingToken: 3,
    status: 'active',
    cleanupPolicy: 'L1',
    expiresAt: Date.now() + 60_000,
    taskId: 'task-A',
    workUnitId: 'wu-A',
    ...overrides,
  };
}

interface FakeDriver extends UiDriver {
  seenLeaseIds: string[];
  actCount: number;
  observeCount: number;
}

function makeFakeDriver(opts: { actBehavior?: (action: UiAction, n: number) => Partial<UiActionResult>; outline?: string } = {}): FakeDriver {
  const d: FakeDriver = {
    kind: 'baguette',
    seenLeaseIds: [],
    actCount: 0,
    observeCount: 0,
    supports: () => true,
    observe: async (lease: DeviceLease) => {
      d.seenLeaseIds.push(lease.nativeId);
      d.observeCount++;
      const outline = opts.outline ?? `Screen labels: Home_OK Settings Cancel`;
      const obs: UiObservation = {
        outline,
        affordances: [{ label: 'Home_OK' }, { label: 'Settings' }],
        capturedAt: Date.now(),
      };
      return obs;
    },
    act: async (lease: DeviceLease, action: UiAction): Promise<UiActionResult> => {
      d.seenLeaseIds.push(lease.nativeId);
      d.actCount++;
      const b = opts.actBehavior ? opts.actBehavior(action, d.actCount) : { verdict: 'confirmed' as const, ok: true, summary: 'ok' };
      return { summary: '', crashDetected: false, verdict: 'confirmed', ...b } as UiActionResult;
    },
    capture: async (lease: DeviceLease) => {
      d.seenLeaseIds.push(lease.nativeId);
      return { sha256: crypto.createHash('sha256').update('png-bytes').digest('hex'), sizeBytes: 1234, mediaType: 'image/png', kind: 'screenshot' };
    },
    setCondition: async (lease: DeviceLease, _c: DeviceCondition) => {
      d.seenLeaseIds.push(lease.nativeId);
    },
  };
  return d;
}

function toolByName(tools: MobileToolSet, name: string) {
  const t = tools.find((x) => x.name === name);
  if (!t) throw new Error(`tool ${name} missing`);
  return t;
}

const TARGET_ARGS: Record<string, Record<string, unknown>> = {
  mobile_observe: { includeScreenshot: false },
  mobile_act: { kind: 'tap', label: 'Settings' },
  mobile_wait_for: { label: 'Home_OK', timeoutMs: 500 },
  mobile_screenshot: {},
  mobile_conditions: { condition: { kind: 'appearance', value: 'dark' } },
  mobile_finish: { outcome: 'pass', summary: 'verified all criteria' },
};

describe('M3-EVD-03 mobile_* toolset', () => {
  it('produces the 6 tools with ToolGateway-compatible ToolDef fields and registers cleanly', () => {
    const driver = makeFakeDriver();
    const tools = createMobileTools({ driverResolver: driver, leaseProvider: () => makeLease() });
    expect(tools.map((t) => t.name).sort()).toEqual([...MOBILE_TOOL_NAMES].sort());

    const registered: string[] = [];
    const fakeRegistry = {
      register(def: { name: string; description: string; inputSchema: { safeParse?: unknown }; requiredScopes: string[]; handler: unknown }) {
        expect(typeof def.name).toBe('string');
        expect(typeof def.description).toBe('string');
        expect(typeof def.inputSchema.safeParse).toBe('function');
        expect(Array.isArray(def.requiredScopes)).toBe(true);
        expect(def.requiredScopes.length).toBeGreaterThan(0);
        expect(typeof def.handler).toBe('function');
        registered.push(def.name);
      },
    };
    registerMobileTools(fakeRegistry, tools);
    expect(registered.sort()).toEqual([...MOBILE_TOOL_NAMES].sort());
  });

  it('rejects forged udid/serial/deviceId fields via strict schema and never touches forged device even when bypassing schema', async () => {
    const driver = makeFakeDriver();
    const lease = makeLease();
    const tools = createMobileTools({ driverResolver: driver, leaseProvider: () => lease });

    for (const t of tools) {
      const forged = { ...TARGET_ARGS[t.name], udid: 'FORGED-UDID-999', serial: 'FORGED-SERIAL', deviceId: 'evil-device' };
      const parsed = t.inputSchema.safeParse(forged);
      expect(parsed.success, `${t.name} must reject forged udid via strict schema`).toBe(false);

      // Even if caller bypasses inputSchema, handler safeParse rejects forged keys before any driver call.
      const res = await t.handler(forged as never, { bindingContext: { taskId: 'task-A', workUnitId: 'wu-A' } });
      expect(res.isError).toBe(true);
    }
    expect(driver.seenLeaseIds.length).toBe(0); // forged params never reached driver at all

    // Clean args drive ONLY the lease's device.
    for (const t of tools) {
      await t.handler({ ...TARGET_ARGS[t.name] } as never, { bindingContext: { taskId: 'task-A', workUnitId: 'wu-A' } });
    }
    expect(driver.seenLeaseIds.length).toBeGreaterThan(0);
    for (const nativeId of driver.seenLeaseIds) {
      expect(nativeId).toBe('REAL-LEASE-UDID-001');
    }

    // No lease -> refuse without touching driver.
    const beforeCount = driver.actCount;
    const noLeaseTools = createMobileTools({ driverResolver: driver, leaseProvider: () => null });
    const r = await noLeaseTools.find((t) => t.name === 'mobile_act')!.handler({ kind: 'tap', label: 'A' });
    expect(r.isError).toBe(true);
    expect(driver.actCount).toBe(beforeCount);

    // WorkUnit / task binding mismatch -> refuse.
    const mismatchTools = createMobileTools({ driverResolver: driver, leaseProvider: () => lease });
    const rm = await mismatchTools.find((t) => t.name === 'mobile_act')!.handler(
      { kind: 'tap', label: 'A' },
      { bindingContext: { taskId: 'OTHER-TASK' } },
    );
    expect(rm.isError).toBe(true);
  });

  it('caps every mobile tool payload text at <=2KB and total payload under maxInlineBytes', async () => {
    const hugeOutline = '巨大 outline <tag> '.repeat(5_000);
    const driver = makeFakeDriver({ outline: hugeOutline });
    const tools = createMobileTools({ driverResolver: driver, leaseProvider: () => makeLease() });

    for (const t of tools) {
      const args = t.name === 'mobile_act'
        ? { kind: 'type_text', text: 'x'.repeat(500) }
        : TARGET_ARGS[t.name];
      const res: MobileToolResult = await t.handler(args as never, undefined);
      const textBytes = Buffer.byteLength(res.content[0].text, 'utf8');
      expect(textBytes, `${t.name} text bytes ${textBytes}`).toBeLessThanOrEqual(MAX_MOBILE_TOOL_TEXT_BYTES);
      const totalBytes = Buffer.byteLength(JSON.stringify(res), 'utf8');
      expect(totalBytes, `${t.name} total payload ${totalBytes}`).toBeLessThanOrEqual(t.maxInlineBytes);
    }
  });

  it('enforces crash-stop and 3-no-progress guardrails and coerces dishonest mobile_finish pass', async () => {
    // Crash scenario.
    const crashDriver = makeFakeDriver({
      actBehavior: () => ({ verdict: 'crash_detected', ok: false, crashDetected: true, summary: 'SIGABRT crash' }),
    });
    const tools = createMobileTools({ driverResolver: crashDriver, leaseProvider: () => makeLease() });
    const act = toolByName(tools, 'mobile_act');
    const r1 = await act.handler({ kind: 'tap', label: 'Boom' });
    expect(r1.isError).toBe(true);
    expect(tools.session.crashed).toBe(true);
    expect(tools.session.noProgressStreak).toBe(0);

    const r2 = await act.handler({ kind: 'tap', label: 'AfterCrash' });
    expect(r2.isError).toBe(true);
    // After crash, mobile_act refuses further actions; actCount only counts the first crash act (plus 1 for second attempt? handler early-returns before driver.act -> unchanged).
    expect(crashDriver.actCount).toBe(1);

    const fin = await toolByName(tools, 'mobile_finish').handler({ outcome: 'pass', summary: 'looks good to me' });
    expect(fin.structuredContent?.outcome).toBe('fail');

    // Stagnation scenario: 3 sent_no_change actions -> pass coerced to inconclusive.
    const stagDriver = makeFakeDriver({ actBehavior: () => ({ verdict: 'sent_no_change', ok: false, changed: false, summary: 'no change' }) });
    const tools2 = createMobileTools({ driverResolver: stagDriver, leaseProvider: () => makeLease() });
    for (let i = 0; i < 3; i++) await toolByName(tools2, 'mobile_act').handler({ kind: 'tap', label: 'Same' });
    expect(tools2.session.noProgressStreak).toBe(3);
    const fin2 = await toolByName(tools2, 'mobile_finish').handler({ outcome: 'pass', summary: 'trust me' });
    expect(fin2.structuredContent?.outcome).toBe('inconclusive');
  });

  it('mobile_wait_for and mobile_conditions validate required parameters and call lease-bound driver', async () => {
    const driver = makeFakeDriver();
    const tools = createMobileTools({ driverResolver: driver, leaseProvider: () => makeLease() });
    const wf = toolByName(tools, 'mobile_wait_for');
    const bad = await wf.handler({});
    expect(bad.isError).toBe(true);

    const ok = await wf.handler({ label: 'Home_OK', timeoutMs: 300 });
    expect(ok.isError ?? false).toBe(false);

    const cond = toolByName(tools, 'mobile_conditions');
    const noCond = await cond.handler({});
    expect(noCond.isError).toBe(true);
    const condOk = await cond.handler({ condition: { kind: 'network', network: 'offline' } });
    expect(condOk.isError ?? false).toBe(false);
  });
});

describe('M3-EVD-03 ui-verifier AgentProfile', () => {
  it('ui-verifier.json validates against schema with exact 6 tools, pass/fail/inconclusive output schema and guardrail instructions', () => {
    const p = loadUiVerifierProfile();
    expect(() => UiVerifierProfileSchema.parse(p)).not.toThrow();
    expect(p.id).toBe('ui-verifier');
    expect(p.role).toBe('verifier');
    expect([...p.allowedTools].sort()).toEqual([...MOBILE_TOOL_NAMES].sort());
    expect(p.outputSchema.properties.outcome.enum).toEqual(['pass', 'fail', 'inconclusive']);
    expect(p.outputSchema.properties.findings).toBeTruthy();
    for (const kw of ['successCriteria', 'label', 'crash', 'inconclusive', 'mobile_finish', 'mobile_observe']) {
      expect(p.instructions).toContain(kw);
    }

    const prompt = buildUiVerifierSystemPrompt({ successCriteria: ['AC-1: label Home_OK visible'], scenarioId: 'sc1' });
    expect(prompt).toContain('AC-1: label Home_OK visible');
    expect(prompt).toContain('mobile_finish');
  });
});

describe('M3-EVD-03 EvidencePack HTML report', () => {
  function mkEv(id: string, verdict: 'pass' | 'fail' | 'inconclusive', extra: Partial<EvidencePackEvidenceItem> = {}): EvidencePackEvidenceItem {
    const sha = crypto.createHash('sha256').update(id).digest('hex');
    return {
      id,
      kind: 'ui_test',
      verdict,
      treeHash: 'tree-pack-123',
      summary: `${id} summary`,
      createdAt: 1_700_000_000_000,
      artifacts: [{ sha256: sha, sizeBytes: 100, kind: 'screenshot' }],
      ...extra,
    } as EvidencePackEvidenceItem;
  }

  it('escapes injected <script> in logs/summaries/goals, enforces no-script CSP, safe image src and distinguishes all 4 statuses', () => {
    const malicious = '<script>alert("xss")</script><img src=x onerror=alert(2)>';
    const evidence: EvidencePackEvidenceItem[] = [
      mkEv('EV-PASS', 'pass', { criterionId: 'AC-1', summary: 'login works' }),
      mkEv('EV-FAIL', 'fail', { criterionId: 'AC-2', summary: `assert failed ${malicious}`, failureLogTail: `${malicious}\nError: expected 1 got 2` }),
      mkEv('EV-INC', 'inconclusive', { criterionId: 'AC-3', summary: 'inconclusive due to timeout' }),
    ];
    const html = buildEvidencePackHtml(
      {
        title: 'Report <script>bad()</script>',
        goal: `Goal ${malicious}`,
        treeHash: 'tree-pack-123',
        evidence,
        skippedItems: [{ criterionId: 'AC-4', title: '折叠屏横屏', reason: '设备池无该机型，未测' }],
        steps: [
          { stepIndex: 1, action: { kind: 'tap', label: malicious }, verdict: 'confirmed', uiSummaryBefore: '<script>before()</script>', uiSummaryAfter: 'after ok', screenshotArtifactId: 'shot1' },
        ],
      },
      (ref) => {
        if (typeof ref === 'string' && ref === 'shot1') return 'data:image/jpeg;base64,/9j/4AAQSkZJRg==';
        if (typeof ref === 'object' && ref.criterionId) return 'https://evil.example/should-not-embed.png';
        return 'data:image/jpeg;base64,/9j/4AAQSkZJRg==';
      },
    );

    // CSP strict no scripts & no external connections.
    expect(html).toContain('http-equiv="Content-Security-Policy"');
    expect(html).toContain(EVIDENCE_PACK_CSP);
    expect(html).toContain("script-src 'none'");
    expect(html).toContain("default-src 'none'");

    // No executable script tag or unescaped injection.
    expect(html.toLowerCase()).not.toContain('<script');
    expect(html).not.toContain('<img src=x onerror=');
    expect(html).toContain('&lt;script&gt;');

    // Safe data URI embedded; no external http(s) or javascript: image src.
    expect(html).toContain('src="data:image/jpeg;base64,');
    expect(html).not.toContain('src="https://');
    expect(html).not.toContain('src="javascript:');

    // All four statuses explicitly present & labelled.
    for (const status of ['PASS', 'FAIL', 'INCONCLUSIVE', 'SKIPPED (未测)']) {
      expect(html).toContain(status);
    }
    for (const sec of ['id="goal"', 'id="criteria"', 'id="timeline"', 'id="compare"', 'id="failure-logs"', 'id="untested"']) {
      expect(html).toContain(sec);
    }
    expect(html).toContain('Before (执行前)');
    expect(html).toContain('After (执行后)');
    expect(html).toContain('banner verdict-fail');
  });

  it('never gives overall PASS when any item is inconclusive or skipped/untested even if others pass', () => {
    const evidence = [mkEv('EV-1', 'pass', { criterionId: 'AC-1' })];
    const html = buildEvidencePackHtml({
      evidence,
      criteria: [
        { id: 'AC-1', title: 'verified criterion' },
        { id: 'AC-2', title: 'untested criterion' },
      ],
      skippedItems: ['AC-2 untested'],
    });
    expect(html).toContain('banner verdict-inconclusive');
    expect(html).not.toContain('banner verdict-pass');
  });
});
