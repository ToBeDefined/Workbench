import { describe, expect, it } from 'vitest';
import { triageFailure } from '../src/triage.js';

describe('triageFailure smart triage rules and confidence discipline', () => {
  it('backend HTTP 502 with healthy device is infra/inconclusive with routeToWriter=false, never local high-conf UI bug', () => {
    const d = triageFailure({
      commandExitCode: 1,
      logDigest: 'Step assertVisible failed after HTTP 502 Bad Gateway from backend /api/state',
      uiState: { visibleText: 'Loading…' },
      deviceHealth: { status: 'healthy', healthy: true },
    });
    expect(['infrastructure_error', 'inconclusive']).toContain(d.category);
    expect(d.category).not.toBe('product_fail');
    expect(d.routeToWriter).toBe(false);
    expect(d.confidence).not.toBe('high');
    expect(d.retryOnSameTree).toBe(true);
    expect(d.reasonCode.length).toBeGreaterThan(0);
    expect(d.ruleHits.length).toBeGreaterThan(0);
  });

  it('app crash top frame pointing at our repo source with healthy device routes to writer with high confidence', () => {
    const d = triageFailure({
      commandExitCode: 1,
      logDigest: 'UI test aborted due to application process crash',
      crashReportSummary: {
        isAppCodeCrash: true,
        exceptionType: 'EXC_BREAKPOINT',
        signal: 'SIGTRAP',
        topFrames: [
          { symbol: 'ToySettingsStore.applyBug()', imagePath: '/tmp/Toy.app/ToySettingsStore', isAppFrame: true },
        ],
        source: 'Sources/Toy/ToySettingsStore.swift:42',
      },
      deviceHealth: { status: 'healthy', healthy: true },
    });
    expect(d.category).toBe('product_fail');
    expect(d.confidence).toBe('high');
    expect(d.routeToWriter).toBe(true);
    expect(d.retryOnSameTree).toBe(false);
    expect(d.reasonCode).toBe('APP_CRASH_TOP_FRAME_IN_REPO_SOURCE');
  });

  it('device health anomaly vetoes product high confidence even when crash frames mention app', () => {
    const d = triageFailure({
      commandExitCode: 1,
      logDigest: 'Connection to simulator lost; crash observed',
      crashReportSummary: { isAppCodeCrash: true, source: 'Sources/App/Foo.swift' },
      deviceHealth: { status: 'offline', offline: true, healthy: false },
    });
    expect(d.category).toBe('infrastructure_error');
    expect(d.routeToWriter).toBe(false);
    expect(!(d.category === 'product_fail' && d.confidence === 'high')).toBe(true);
    expect(d.reasonCode).toBe('DEVICE_HEALTH_UNHEALTHY_VETO_PRODUCT');
  });

  it('low-confidence unknown facts default to inconclusive without routing to writer; all outputs have reasonCode and route formula invariant', () => {
    const rngInputs = [
      { commandExitCode: 1, logDigest: 'weird exit', deviceHealth: { status: 'healthy' } },
      { commandExitCode: null, logDigest: '' },
      { commandExitCode: 0, logDigest: 'ok' },
      { commandExitCode: 1, logDigest: 'timeout', deviceHealth: { healthy: true } },
      { commandExitCode: 1, logDigest: 'assertion failed expected: 1 but was: 2', deviceHealth: { healthy: true } },
      { commandExitCode: 1, logDigest: 'boot timed out', deviceHealth: { healthy: true } },
    ];
    for (const inp of rngInputs) {
      const d = triageFailure(inp);
      expect(typeof d.reasonCode).toBe('string');
      expect(d.reasonCode.length).toBeGreaterThan(0);
      expect(d.evidenceExcerpt.length).toBeLessThanOrEqual(400);
      expect(d.routeToWriter).toBe(d.category === 'product_fail' && d.confidence !== 'low');
    }
    const low = triageFailure({ commandExitCode: 1, logDigest: 'unrecognized noise line without pattern' });
    expect(low.category).toBe('inconclusive');
    expect(low.confidence).toBe('low');
    expect(low.routeToWriter).toBe(false);

    for (let i = 0; i < 200; i++) {
      const d = triageFailure({
        commandExitCode: (i % 3) - 1,
        logDigest: ['random', 'HTTP 503', 'AssertionError expected: true but was: false', 'xpc connection invalid', 'boot timeout'][i % 5] + ':' + i,
        crashReportSummary: i % 7 === 0 ? { isAppCodeCrash: true, source: 'Sources/A.swift' } : undefined,
        deviceHealth: i % 4 === 0 ? { healthy: true } : i % 4 === 1 ? { healthy: false, offline: true } : undefined,
      });
      expect(d.reasonCode.length).toBeGreaterThan(0);
      expect(d.routeToWriter).toBe(d.category === 'product_fail' && d.confidence !== 'low');
    }
  });
});
