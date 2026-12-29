import { classifyFailure } from './failure-classify.js';

export type TriageCategory = 'product_fail' | 'infrastructure_error' | 'inconclusive';
export type TriageConfidence = 'high' | 'medium' | 'low';

export interface TriageDecision {
  category: TriageCategory;
  confidence: TriageConfidence;
  retryOnSameTree: boolean;
  routeToWriter: boolean;
  reasonCode: string;
  evidenceExcerpt: string;
  ruleHits: string[];
}

export interface TriageFailureInput {
  commandExitCode: number | null;
  logDigest: unknown;
  crashReportSummary?: unknown;
  uiState?: unknown;
  deviceHealth?: unknown;
}

function isRecord(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

function textFromAny(v: unknown, depth = 0): string {
  if (v === null || v === undefined || depth > 3) return '';
  if (typeof v === 'string') return v;
  if (typeof v === 'number' || typeof v === 'boolean') return String(v);
  if (Array.isArray(v)) return v.map((x) => textFromAny(x, depth + 1)).filter(Boolean).join('\n');
  if (isRecord(v)) {
    const parts: string[] = [];
    for (const [k, val] of Object.entries(v)) {
      if (typeof val === 'string' || typeof val === 'number' || Array.isArray(val)) {
        const t = textFromAny(val, depth + 1);
        if (t) parts.push(`${k}: ${t}`);
      } else if (isRecord(val) && depth < 2) {
        parts.push(textFromAny(val, depth + 1));
      }
    }
    return parts.join('\n');
  }
  return '';
}

function normDeviceHealth(dh: unknown): { healthy: boolean; unhealthy: boolean; text: string } {
  if (dh === undefined || dh === null) return { healthy: false, unhealthy: false, text: '' };
  const text = textFromAny(dh);
  if (typeof dh === 'string') {
    const bad = /offline|unhealthy|degraded|unavailable|quarantined|disconnect|boot timeout|xpc|not responding/i.test(dh);
    const ok = /healthy|ok\b/i.test(dh) && !bad;
    return { healthy: ok, unhealthy: bad, text };
  }
  const r = isRecord(dh) ? dh : {};
  const st = String(r.status ?? r.state ?? '').toLowerCase();
  const anomalies = Array.isArray(r.anomalies) ? r.anomalies.length > 0 : typeof r.anomalies === 'string' && r.anomalies.trim() !== '';
  const unhealthy =
    r.healthy === false ||
    r.ok === false ||
    r.offline === true ||
    r.bootFailed === true ||
    r.xpcError === true ||
    anomalies ||
    ['offline', 'unhealthy', 'degraded', 'quarantined', 'disconnected'].includes(st) ||
    /offline|unhealthy|unavailable|quarantined|boot timeout|xpc.*(?:error|closed)/i.test(text);
  const healthy = !unhealthy && (r.healthy === true || r.ok === true || st === 'healthy' || st === 'ok');
  return { healthy, unhealthy, text };
}

function crashPointsToLocalSource(crash: unknown): { hit: boolean; text: string } {
  const text = textFromAny(crash);
  if (!crash) return { hit: false, text };

  if (isRecord(crash)) {
    if (crash.isAppCodeCrash === true || crash.hasAppCodeFrame === true || crash.appFramePresent === true || crash.topFrameIsApp === true) {
      return { hit: true, text };
    }
    if (typeof crash.appCodeFrames === 'number' && crash.appCodeFrames > 0) return { hit: true, text };
    const frames = Array.isArray(crash.topFrames) ? crash.topFrames : Array.isArray(crash.frames) ? crash.frames : [];
    for (const f of frames) {
      if (isRecord(f)) {
        if (f.isAppFrame === true) return { hit: true, text };
        const fp = String(f.imagePath ?? f.file ?? '');
        if (/\.app\//.test(fp) && !fp.includes('/System/')) return { hit: true, text };
      }
    }
  }

  // Symbol/file heuristic: project source file (.swift/.kt/.dart/.ts under app source dirs) in crash frames, excluding system libs.
  const hasAppFile = /(?:Sources\/|src\/|app\/src\/)[^\s:]*\.(?:swift|kt|kts|java)|\b[A-Z][A-Za-z0-9_]+\.(?:swift|kt)\b/.test(text);
  const hasSystemOnlyTop = /libswiftCore|libdispatch|CoreFoundation|libsystem_kernel|libsystem_pthread/.test(text.split('\n').slice(0, 3).join(' '));
  const hasSymbolPrefix = /\b[A-Za-z_][A-Za-z0-9_]*\.(?:App|AppModule|Toy\w*|ToggleStore|MainActivity|Presenter)\.[A-Za-z0-9_]+/.test(text);
  return { hit: hasAppFile || hasSymbolPrefix || (!hasSystemOnlyTop && /Sources\//.test(text)), text };
}

function buildDecision(partial: Omit<TriageDecision, 'routeToWriter'>): TriageDecision {
  const routeToWriter = partial.category === 'product_fail' && partial.confidence !== 'low';
  const retryOnSameTree = partial.category === 'product_fail' ? false : partial.retryOnSameTree;
  return {
    ...partial,
    retryOnSameTree,
    routeToWriter,
    reasonCode: partial.reasonCode || 'UNSPECIFIED_TRIAGE_REASON',
    evidenceExcerpt: partial.evidenceExcerpt.slice(0, 400),
    ruleHits: partial.ruleHits.length > 0 ? partial.ruleHits : ['default.explicit_fallback_rule'],
  };
}

export function routeToWriterForDecision(d: Pick<TriageDecision, 'category' | 'confidence'>): boolean {
  return d.category === 'product_fail' && d.confidence !== 'low';
}

export function triageFailure(input: TriageFailureInput): TriageDecision {
  const dh = normDeviceHealth(input.deviceHealth);
  const logText = textFromAny(input.logDigest);
  const crashInfo = crashPointsToLocalSource(input.crashReportSummary);
  const uiText = textFromAny(input.uiState);
  const fullText = [logText, crashInfo.text, uiText, dh.text].filter(Boolean).join('\n');
  const ruleHits: string[] = [];
  const firstLine = fullText.split('\n').find((l) => l.trim().length > 0) ?? `exitCode=${input.commandExitCode}`;

  // 1. Device health anomaly has a one-vote veto against high-confidence local product bug classification.
  if (dh.unhealthy) {
    ruleHits.push('health.device_unhealthy_veto', 'veto.product_high_confidence_blocked');
    return buildDecision({
      category: 'infrastructure_error',
      confidence: 'high',
      retryOnSameTree: true,
      reasonCode: 'DEVICE_HEALTH_UNHEALTHY_VETO_PRODUCT',
      evidenceExcerpt: (dh.text.split('\n')[0] ?? firstLine).slice(0, 400),
      ruleHits,
    });
  }

  // 2. Backend 5xx with healthy device: not a local UI code bug by default.
  if (/\b50[234]\b|HTTP\/[\d.]+\s+50[234]|Bad Gateway|Service Unavailable|Gateway Time-out|upstream connect error/i.test(fullText)) {
    ruleHits.push('log.http_5xx_backend_signal', 'health.device_healthy_for_backend_rule');
    return buildDecision({
      category: 'infrastructure_error',
      confidence: 'medium',
      retryOnSameTree: true,
      reasonCode: 'BACKEND_5XX_UPSTREAM_ERROR',
      evidenceExcerpt: (fullText.split('\n').find((l) => /50[234]|Bad Gateway|upstream/i.test(l)) ?? firstLine).slice(0, 400),
      ruleHits,
    });
  }

  // 3. Crash stack top points to our repo code AND device is healthy -> high confidence product failure routed to writer.
  if (crashInfo.hit && dh.healthy) {
    ruleHits.push('crash.top_frame_local_source', 'health.device_explicitly_healthy');
    return buildDecision({
      category: 'product_fail',
      confidence: 'high',
      retryOnSameTree: false,
      reasonCode: 'APP_CRASH_TOP_FRAME_IN_REPO_SOURCE',
      evidenceExcerpt: (crashInfo.text.split('\n').find((l) => /\.swift|\.kt|Sources\/|src\//.test(l)) ?? crashInfo.text.split('\n')[0] ?? firstLine).slice(0, 400),
      ruleHits,
    });
  }

  // Fuse base log classification rules from failure-classify.
  const base = classifyFailure({ message: logText, crashDetected: /crash|EXC_/i.test(crashInfo.text), isAppCodeCrash: crashInfo.hit || undefined });
  ruleHits.push(`base.${base.matchedRule}`);

  if (base.category === 'infrastructure_error') {
    ruleHits.push('fusion.base_infra_rule_high_confidence');
    return buildDecision({
      category: 'infrastructure_error',
      confidence: 'high',
      retryOnSameTree: true,
      reasonCode: `TRIAGE_${base.reasonCode}`,
      evidenceExcerpt: base.evidenceExcerpt || firstLine,
      ruleHits,
    });
  }

  if (base.category === 'product_fail') {
    const high = crashInfo.hit || /XCTAssert\w*\s+failed|AssertionError|expected:.*but was:/i.test(fullText);
    ruleHits.push(high ? 'confidence.assertion_or_crash_high' : 'confidence.generic_product_medium');
    return buildDecision({
      category: 'product_fail',
      confidence: high ? 'high' : 'medium',
      retryOnSameTree: false,
      reasonCode: high ? 'LOCAL_ASSERT_OR_CRASH_PRODUCT_FAIL' : 'PRODUCT_FAILURE_MEDIUM_CONFIDENCE',
      evidenceExcerpt: base.evidenceExcerpt || firstLine,
      ruleHits,
    });
  }

  // 4. UI assertion/expectation mismatch text if logDigest was terse.
  if (/(?:Expected|expected)[^\n]{0,80}(?:not equal|but was|missing)|assertVisible[^\n]{0,40}failed/i.test(uiText + '\n' + logText)) {
    ruleHits.push('ui.expected_mismatch_present');
    return buildDecision({
      category: 'product_fail',
      confidence: 'medium',
      retryOnSameTree: false,
      reasonCode: 'UI_EXPECTATION_MISMATCH_MEDIUM_CONFIDENCE',
      evidenceExcerpt: (uiText.split('\n')[0] ?? firstLine).slice(0, 400),
      ruleHits,
    });
  }

  // 5. Low confidence default: inconclusive observation, NEVER routed to writer to change code blindly.
  ruleHits.push('fallback.low_confidence_inconclusive_no_writer');
  return buildDecision({
    category: 'inconclusive',
    confidence: 'low',
    retryOnSameTree: true,
    reasonCode: input.commandExitCode === 0 ? 'EXIT_ZERO_NO_FAILURE_CONFIRMED' : 'LOW_CONFIDENCE_INCONCLUSIVE_NO_WRITER',
    evidenceExcerpt: firstLine.slice(0, 400),
    ruleHits,
  });
}
