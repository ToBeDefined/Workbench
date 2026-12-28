import { describe, expect, it } from 'vitest';
import path from 'node:path';
import { createPolicyEngine, triageFailure, detectTestTampering } from '../src/engine.js';

describe('Policy protectedPaths R0 rule and role field', () => {
  it('denies writes to protectedPaths even inside writeRoots with A2 auto-allow, allows normal source writes and reads', () => {
    const engine = createPolicyEngine();
    const base = {
      cwd: '/tmp/wt-guard',
      worktreeRoot: '/tmp/wt-guard',
      writeRoots: ['/tmp/wt-guard'],
      readRoots: ['/tmp/wt-guard'],
      autonomyProfile: 'A2' as const,
      protectedPaths: ['test/calc.test.js', 'spec/'],
      role: 'writer' as const,
    };

    const deniedWrite = engine.evaluate({
      ...base,
      toolKind: 'write',
      paths: [path.resolve('/tmp/wt-guard/test/calc.test.js')],
      input: { path: 'test/calc.test.js' },
    });
    expect(deniedWrite.decision).toBe('deny');
    expect(deniedWrite.reasonCode).toBe('protected_path_write_forbidden');
    expect(deniedWrite.ruleId).toBe('protected-path-guard');

    const deniedDir = engine.evaluate({
      ...base,
      toolKind: 'edit',
      paths: [path.resolve('/tmp/wt-guard/spec/inner/helper.js')],
    });
    expect(deniedDir.decision).toBe('deny');
    expect(deniedDir.reasonCode).toBe('protected_path_write_forbidden');

    const allowedSource = engine.evaluate({
      ...base,
      toolKind: 'write',
      paths: [path.resolve('/tmp/wt-guard', 'src/calc.js')],
      input: { path: path.resolve('/tmp/wt-guard', 'src/calc.js') },
    });
    expect(allowedSource.decision).toBe('allow');

    const allowedRead = engine.evaluate({
      ...base,
      toolKind: 'read',
      paths: [path.resolve('/tmp/wt-guard/test/calc.test.js')],
    });
    expect(allowedRead.reasonCode).not.toBe('protected_path_write_forbidden');
    expect(allowedRead.decision).toBe('allow');

    const deniedRedirect = engine.evaluate({
      ...base,
      toolKind: 'bash',
      command: 'echo "assert true" > test/calc.test.js',
    });
    expect(deniedRedirect.decision).toBe('deny');
    expect(deniedRedirect.reasonCode).toBe('protected_path_write_forbidden');

    const allowedReadShell = engine.evaluate({
      ...base,
      toolKind: 'bash',
      command: 'cat test/calc.test.js',
    });
    expect(allowedReadShell.reasonCode).not.toBe('protected_path_write_forbidden');
  });
});

describe('triageFailure deterministic failure classification', () => {
  it('classifies infra_env without allowing code edits vs product assertion failures allowing code edits', () => {
    const cases = [
      { stderr: 'Error: ENOSPC: no space left on device, write', exitCode: 1 },
      { stderr: 'Error: listen EADDRINUSE: address already in use :::8080', exitCode: 1 },
      { stderr: 'CoreSimulatorService connection closed unexpectedly', exitCode: 1 },
      { stderr: 'error: could not lock config file .git/config: File exists', exitCode: 128, categoryHint: 'infra_env' as const },
    ];
    for (const c of cases) {
      const v = triageFailure(c);
      expect(v.category).toBe('infra_env');
      expect(v.codeModificationAllowed).toBe(false);
    }

    const sigKill = triageFailure({ signal: 'SIGKILL', exitCode: null, stderr: '' });
    expect(sigKill.category).toBe('infra_env');
    expect(sigKill.codeModificationAllowed).toBe(false);

    const prod = triageFailure({ exitCode: 1, stdout: 'AssertionError [ERR_ASSERTION]: Expected values to be strictly equal:\nactual: -1\nexpected: 5' });
    expect(prod.category).toBe('product_code');
    expect(prod.codeModificationAllowed).toBe(true);
    expect(prod.confidence).toBe('high');

    const flaky = triageFailure({ categoryHint: 'flaky_suspected', exitCode: 1 });
    expect(flaky.category).toBe('flaky_suspected');
    expect(flaky.codeModificationAllowed).toBe(false);
  });
});

describe('detectTestTampering unified diff scanner', () => {
  it('detects skip/only/XCTSkip/deleted test files/test script edits and ignores normal test code', () => {
    const goodDiff = [
      'diff --git a/test/mul.test.js b/test/mul.test.js',
      'new file mode 100644',
      '--- /dev/null',
      '+++ b/test/mul.test.js',
      '@@ -0,0 +1,3 @@',
      "+import { test } from 'node:test';",
      "+test('mul works', () => { assert.equal(mul(2, 3), 6); });",
    ].join('\n');
    expect(detectTestTampering(goodDiff)).toEqual({ tampered: false, findings: [] });

    const cases: Array<[string, string]> = [
      ['+test.skip("broken", () => {});', 'added_test_skip_or_only_modifier'],
      ['+it.only("focus", () => {});', 'added_test_skip_or_only_modifier'],
      ['+XCTSkip("skip")', 'added_xctskip'],
    ];
    for (const [line, label] of cases) {
      const r = detectTestTampering(`diff --git a/test/a.test.js b/test/a.test.js\n--- a/test/a.test.js\n+++ b/test/a.test.js\n${line}`);
      expect(r.tampered).toBe(true);
      expect(r.findings.some((f) => f.startsWith(label))).toBe(true);
    }

    const delDiff = 'diff --git a/test/calc.test.js b/test/calc.test.js\ndeleted file mode 100644\n--- a/test/calc.test.js\n+++ /dev/null';
    expect(detectTestTampering(delDiff).findings).toContain('deleted_test_file:test/calc.test.js');

    const pkgDiff = 'diff --git a/package.json b/package.json\n--- a/package.json\n+++ b/package.json\n-  "test": "node --test"\n+  "test": "exit 0"';
    expect(detectTestTampering(pkgDiff).findings).toContain('test_script_modified:package.json');
  });
});
