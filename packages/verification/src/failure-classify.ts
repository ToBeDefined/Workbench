export type FailureCategory = 'product_fail' | 'infrastructure_error' | 'inconclusive';

export interface FailureClassifyResult {
  category: FailureCategory;
  classification: FailureCategory;
  reasonCode: string;
  matchedRule: string;
  evidenceExcerpt: string;
  reason: string;
}

export interface FailureFacts {
  message?: string | undefined;
  text?: string | undefined;
  stderr?: string | undefined;
  stdout?: string | undefined;
  logs?: string | undefined;
  logExcerpt?: string | undefined;
  error?: string | undefined;
  stack?: string | undefined;
  exceptionType?: string | undefined;
  signal?: string | undefined;
  exitCode?: number | null | undefined;
  crashDetected?: boolean | undefined;
  isAppCodeCrash?: boolean | undefined;
  crashReportExcerpt?: string | undefined;
  failedTests?: number | undefined;
  failures?: number | undefined;
  assertionFailed?: boolean | undefined;
  timedOut?: boolean | undefined;
  timeoutKind?: string | undefined;
  terminationReason?: string | undefined;
}

interface Rule {
  id: string;
  category: FailureCategory;
  reasonCode: string;
  pattern: RegExp;
  description: string;
}

// Priority-ordered deterministic rules: strong infra signals first (offline/XPC/boot timeout), then assertions/app crash.
const RULES: Rule[] = [
  {
    id: 'R01_SIMULATOR_OFFLINE',
    category: 'infrastructure_error',
    reasonCode: 'SIMULATOR_OFFLINE_OR_DISCONNECTED',
    pattern: /simulator[^\n.]{0,60}(?:offline|unavailable|disconnected)|device[^\n.]{0,40}(?:offline|disconnected|not found)|adb[^\n]{0,40}offline|CoreSimulator[^\n]{0,60}(?:unavailable|timeout|timed out|crashed)|unable to lookup in current state|Failed to start launchd|simulator service (?:is )?unavailable/i,
    description: 'Simulator or device offline / disconnected infrastructure state',
  },
  {
    id: 'R02_XPC_CONNECTION',
    category: 'infrastructure_error',
    reasonCode: 'XPC_CONNECTION_ERROR',
    pattern: /XPCConnection|NSXPC|xpc[_ -]connection[^\n]{0,80}(?:error|invalid|closed|interrupt|failed|unavailable)|connection to (?:service|CoreSimulator|com\.apple\.)[^\n]{0,60}(?:invalid|interrupted|failed)|Mach error[^\n]{0,60}(?:service|bootstrap|invalid name)/i,
    description: 'XPC / host-service IPC connection failure (infrastructure)',
  },
  {
    id: 'R03_BOOT_TIMEOUT',
    category: 'infrastructure_error',
    reasonCode: 'SIMULATOR_OR_EMULATOR_BOOT_TIMEOUT',
    pattern: /boot[^\n]{0,60}(?:timed out|timeout)|timed out[^\n]{0,60}(?:boot|booting)|bootstatus[^\n]{0,60}(?:timed out|timeout|failed)|failed to boot|sys\.boot_completed[^\n]{0,60}timeout/i,
    description: 'Simulator/AVD boot timeout (infrastructure)',
  },
  {
    id: 'R04_EMULATOR_OR_RUNNER_INFRA',
    category: 'infrastructure_error',
    reasonCode: 'TOOLCHAIN_OR_RUNTIME_INFRASTRUCTURE_FAILURE',
    pattern: /(?:adb|simctl|xcodebuild|baguette|sim-use)[^\n]{0,40}ENOENT|spawn [^\n]{0,30}ENOENT|Gradle Daemon[^\n]{0,80}(?:stopped|died|disappeared|OutOfMemoryError)|java\.lang\.OutOfMemoryError: Java heap space|runner (?:process )?crashed|No space left on device|ENOSPC|no available (?:ios )?(?:simulator|device)|failed to acquire (?:device|simulator|emulator) lease|lease_expired.*device/i,
    description: 'Toolchain, daemon or runner infrastructure failure',
  },
  {
    id: 'R05_ASSERTION_OR_TEST_FAILURE',
    category: 'product_fail',
    reasonCode: 'ASSERTION_OR_TEST_FAILURE',
    pattern: /XCTAssert\w*\s+failed|AssertionError|assertion failed|expected:\s*.+?\s+but was:|Expected:[^\n]+Received:|expect\([^\n]*\)\.to[A-Z]\w*\([^)]*\)|FATAL EXCEPTION[^\n]{0,80}\n[\s\S]{0,200}AssertionError/i,
    description: 'Explicit test assertion / JUnit assertion failure',
  },
  {
    id: 'R06_APP_CRASH_PRODUCT',
    category: 'product_fail',
    reasonCode: 'APP_PROCESS_CRASH',
    pattern: /app (?:crashed|crash)|application crashed|EXC_BAD_ACCESS|EXC_CRASH|SIGSEGV|SIGABRT|Fatal error: /i,
    description: 'Application process crash (no higher-priority infra signature matched)',
  },
];

function collectText(facts: FailureFacts | string | unknown): string {
  if (typeof facts === 'string') return facts;
  if (!facts || typeof facts !== 'object') return '';
  const f = facts as Record<string, unknown>;
  const parts: string[] = [];
  for (const k of ['message', 'text', 'stderr', 'stdout', 'logs', 'logExcerpt', 'error', 'stack', 'exceptionType', 'signal', 'crashReportExcerpt', 'terminationReason', 'timeoutKind']) {
    const v = f[k];
    if (typeof v === 'string' && v) parts.push(v);
  }
  return parts.join('\n');
}

function excerptAround(text: string, index: number, maxLen = 320): string {
  const clean = text.replace(/\r/g, '');
  const start = Math.max(0, index - 60);
  const slice = clean.slice(start, start + maxLen).split('\n')[0] || clean.slice(start, start + maxLen);
  return slice.trim().slice(0, maxLen);
}

export function classifyFailure(facts: FailureFacts | string): FailureClassifyResult {
  const f: FailureFacts = typeof facts === 'string' ? { message: facts } : (facts ?? {});
  const text = collectText(f);
  const explicitCategory = (f as Record<string, unknown>).category;
  void explicitCategory;

  for (const rule of RULES) {
    const m = rule.pattern.exec(text);
    if (m) {
      return {
        category: rule.category,
        classification: rule.category,
        reasonCode: rule.reasonCode,
        matchedRule: rule.id,
        evidenceExcerpt: excerptAround(text, m.index ?? 0),
        reason: rule.description,
      };
    }
  }

  // Explicit structured fact signals that do not rely on free-text regex.
  if (f.assertionFailed === true || (typeof f.failedTests === 'number' && f.failedTests > 0) || (typeof f.failures === 'number' && f.failures > 0)) {
    return {
      category: 'product_fail',
      classification: 'product_fail',
      reasonCode: 'STRUCTURED_TEST_FAILURE_COUNT',
      matchedRule: 'R07_STRUCTURED_ASSERT_FACTS',
      evidenceExcerpt: (text.split('\n').find((l) => l.trim()) ?? `failedTests=${f.failedTests ?? f.failures}`).slice(0, 320),
      reason: 'Structured test failure count or assertion failure flag present',
    };
  }

  if (f.crashDetected === true && f.isAppCodeCrash !== false) {
    return {
      category: 'product_fail',
      classification: 'product_fail',
      reasonCode: 'STRUCTURED_APP_CRASH',
      matchedRule: 'R08_STRUCTURED_CRASH',
      evidenceExcerpt: (text.split('\n').find((l) => l.trim()) ?? `${f.exceptionType ?? 'crash'} signal=${f.signal ?? 'unknown'}`).slice(0, 320),
      reason: 'App crash detected with app code frame and no infra signature',
    };
  }

  if (f.timedOut === true) {
    return {
      category: 'inconclusive',
      classification: 'inconclusive',
      reasonCode: 'AMBIGUOUS_TIMEOUT_WITHOUT_CAUSE',
      matchedRule: 'R09_AMBIGUOUS_TIMEOUT',
      evidenceExcerpt: (text.slice(0, 200) || 'timedOut=true without boot/offline signature').slice(0, 320),
      reason: 'Generic timeout without distinguishing infrastructure vs product cause',
    };
  }

  return {
    category: 'inconclusive',
    classification: 'inconclusive',
    reasonCode: 'UNKNOWN_FAILURE_SIGNAL',
    matchedRule: 'R10_DEFAULT_INCONCLUSIVE',
    evidenceExcerpt: text.split('\n').find((l) => l.trim())?.slice(0, 320) ?? '',
    reason: 'Failure facts did not match known infrastructure or product rules',
  };
}
