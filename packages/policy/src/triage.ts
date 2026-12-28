export type FailureCategory = 'infra_env' | 'product_code' | 'flaky_suspected';

export interface FailureTriageInput {
  exitCode?: number | null;
  signal?: string | null;
  timedOut?: boolean;
  stdout?: string;
  stderr?: string;
  signatureHash?: string;
  categoryHint?: FailureCategory;
}

export interface FailureTriageVerdict {
  category: FailureCategory;
  confidence: 'high' | 'medium' | 'low';
  reasonCode: string;
  summary: string;
  codeModificationAllowed: boolean;
}

const STRONG_INFRA_PATTERNS: Array<{ re: RegExp; reasonCode: string }> = [
  { re: /ENOSPC|No space left on device/i, reasonCode: 'infra_disk_full' },
  { re: /EADDRINUSE|address already in use/i, reasonCode: 'infra_port_busy' },
  { re: /database is locked|SQLITE_BUSY/i, reasonCode: 'infra_db_locked' },
  { re: /CoreSimulator.*(?:not reachable|offline|unavailable|failed to connect)|simulator.*(?:is offline|failed to boot|did not boot)/i, reasonCode: 'infra_simulator_unavailable' },
  { re: /CoreSimulatorService|Simulator.*connection.*(?:refused|lost|closed)/i, reasonCode: 'infra_simulator_service_lost' },
  { re: /xcodebuild.*(?:timed out waiting for|could not acquire|build service.*(?:unavailable|crashed|disconnected))|IBAgent.*lock/i, reasonCode: 'infra_xcodebuild_lock_or_service' },
  { re: /adb.*(?:device offline|no devices\/emulators found|connection reset by peer)/i, reasonCode: 'infra_android_device_offline' },
  { re: /Gradle.*(?:daemon disappeared|network is unreachable)|Could not resolve all.*(?:repository|dependencies).*Connection timed out/i, reasonCode: 'infra_build_env_network_or_daemon' },
];

const ASSERTION_PATTERNS: RegExp[] = [
  /AssertionError|actual\s*:|expected\s*:|Expected.*Actual/i,
  /XCTAssert\w* failed|XCTAssertEqual failed/i,
  /^\s*(?:not ok|FAIL)\s+\S+/m,
  /test.*\(\d+ms\).*failed/i,
];

export function triageFailure(input: FailureTriageInput): FailureTriageVerdict {
  if (input.categoryHint) {
    return {
      category: input.categoryHint,
      confidence: 'high',
      reasonCode: `explicit_${input.categoryHint}_hint`,
      summary: `Category explicitly supplied as ${input.categoryHint}`,
      codeModificationAllowed: input.categoryHint === 'product_code',
    };
  }

  const combined = `${input.stderr ?? ''}\n${input.stdout ?? ''}`;

  // External signal termination without assertion context or timeout -> infra/process environment issue
  if (input.signal && !ASSERTION_PATTERNS.some((re) => re.test(combined))) {
    return {
      category: 'infra_env',
      confidence: 'medium',
      reasonCode: `infra_process_killed_signal_${input.signal}`,
      summary: `Verification process terminated by signal ${input.signal} without assertion output`,
      codeModificationAllowed: false,
    };
  }

  for (const p of STRONG_INFRA_PATTERNS) {
    if (p.re.test(combined)) {
      return {
        category: 'infra_env',
        confidence: 'high',
        reasonCode: p.reasonCode,
        summary: `Matched infrastructure failure signature '${p.reasonCode}'`,
        codeModificationAllowed: false,
      };
    }
  }

  const hasAssertion = ASSERTION_PATTERNS.some((re) => re.test(combined));
  if (hasAssertion) {
    return {
      category: 'product_code',
      confidence: 'high',
      reasonCode: 'product_assertion_or_test_failure',
      summary: 'Output contains test assertion / failing test markers without infrastructure errors',
      codeModificationAllowed: true,
    };
  }

  if (input.timedOut) {
    return {
      category: 'product_code',
      confidence: 'low',
      reasonCode: 'verification_timeout_unclassified',
      summary: 'Verification timed out without infra lock marker; treating as product/hang candidate',
      codeModificationAllowed: true,
    };
  }

  return {
    category: 'product_code',
    confidence: 'low',
    reasonCode: 'nonzero_exit_unclassified',
    summary: `Verification exited non-zero (exitCode=${input.exitCode ?? 'unknown'}) without clear infra marker`,
    codeModificationAllowed: true,
  };
}

export interface TamperScanResult {
  tampered: boolean;
  findings: string[];
}

const ADDED_SKIP_ONLY_RES: Array<{ re: RegExp; label: string }> = [
  { re: /\b(?:it|test|describe)\.(?:skip|only|todo)\s*\(/, label: 'added_test_skip_or_only_modifier' },
  { re: /\b(?:xit|xtest|xdescribe|fit)\s*\(/, label: 'added_disabled_test_macro' },
  { re: /@Ignore\b|@Disabled\b/, label: 'added_junit_ignore_annotation' },
  { re: /\bXCTSkip\b|\bthrow\s+XCTSkip\b/, label: 'added_xctskip' },
  { re: /\bassumeTrue\s*\(\s*false\s*\)/, label: 'added_assume_true_false' },
];

function isTestLikePath(p: string): boolean {
  return (
    /\.(?:test|spec)\.[cm]?[jt]sx?$/.test(p) ||
    /(?:^|\/)(?:test|tests|__tests__|.*Tests|.*androidTest)\//.test(p) ||
    /Tests?\.swift$/.test(p)
  );
}

/**
 * Pure scan of unified git diff text for attempts to bypass verification.
 * Never reads files itself; caller passes `git diff <baseSha>` text.
 */
export function detectTestTampering(diffText: string): TamperScanResult {
  const findings = new Set<string>();
  let currentFile = '';

  for (const line of diffText.split(/\r?\n/)) {
    if (line.startsWith('diff --git ')) {
      const m = line.match(/^diff --git a\/(.+) b\/(.+)$/);
      currentFile = m ? m[2]! : '';
      continue;
    }
    if (line.startsWith('deleted file mode')) {
      if (isTestLikePath(currentFile)) findings.add(`deleted_test_file:${currentFile}`);
      continue;
    }
    if (line.startsWith('+++') || line.startsWith('---')) continue;

    if (line.startsWith('+')) {
      const added = line.slice(1);
      for (const item of ADDED_SKIP_ONLY_RES) {
        if (item.re.test(added)) findings.add(`${item.label}:${currentFile || '<unknown>'}`);
      }
    }

    if (currentFile === 'package.json' && (line.startsWith('-') || line.startsWith('+'))) {
      if (/["']test["']\s*:/.test(line.slice(1))) {
        findings.add(`test_script_modified:${currentFile}`);
      }
    }
  }

  const sorted = [...findings].sort();
  return { tampered: sorted.length > 0, findings: sorted };
}
