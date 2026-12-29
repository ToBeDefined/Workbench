import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import { fileURLToPath } from 'node:url';
import { afterEach, describe, expect, it } from 'vitest';
import { parseXcresult, detectXcresultToolCapabilities } from '../src/ios/xcresult.js';
import type { XcresultRunCmd } from '../src/ios/xcresult.js';
import { parseIpsCrash, isAppCodeCrash } from '../src/ios/crash-ips.js';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const FIXTURES = path.resolve(HERE, '..', 'fixtures-ios');
const dirs: string[] = [];

afterEach(() => {
  const tmpReal = fs.realpathSync(os.tmpdir());
  while (dirs.length) {
    const d = dirs.pop()!;
    if (!fs.existsSync(d)) continue;
    const real = fs.realpathSync(d);
    if (real.startsWith(tmpReal + path.sep) && path.basename(real).startsWith('wb-ios-res-')) fs.rmSync(real, { recursive: true, force: true });
  }
});

function tempDir(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-ios-res-'));
  dirs.push(d);
  return d;
}

describe('detectXcresultToolCapabilities', () => {
  it('routes real Xcode 27.3 help to get test-results + export attachments and legacy help to legacy get', () => {
    const modernHelp = fs.readFileSync(path.join(FIXTURES, 'xcresult-help-modern.txt'), 'utf8');
    const modern = detectXcresultToolCapabilities(modernHelp);
    expect(modern.mode).toBe('test-results');
    expect(modern.supportsGetTestResults).toBe(true);
    expect(modern.supportsExportAttachments).toBe(true);
    expect(modern.summaryArgv('/tmp/r.xcresult')).toEqual(['xcrun', 'xcresulttool', 'get', 'test-results', 'summary', '--path', '/tmp/r.xcresult']);
    const exp = modern.exportAttachmentsArgv('/tmp/r.xcresult', '/tmp/out', true);
    expect(exp).toEqual(['xcrun', 'xcresulttool', 'export', 'attachments', '--path', '/tmp/r.xcresult', '--output-path', '/tmp/out', '--only-failures']);

    const legacyHelp = fs.readFileSync(path.join(FIXTURES, 'xcresult-help-legacy.txt'), 'utf8');
    const legacy = detectXcresultToolCapabilities(legacyHelp);
    expect(legacy.mode).toBe('legacy-get');
    expect(legacy.supportsGetTestResults).toBe(false);
    expect(legacy.supportsExportAttachments).toBe(false);
  });
});

describe('parseXcresult modern Xcode 27.3 summary/tests/attachments flow', () => {
  it('parses 2 failures with exact IDs, file/line, attachments exported to disk and <=4KB per-failure message', async () => {
    const summary = JSON.parse(fs.readFileSync(path.join(FIXTURES, 'xcresult-summary.json'), 'utf8'));
    const tests = JSON.parse(fs.readFileSync(path.join(FIXTURES, 'xcresult-tests.json'), 'utf8'));
    const help = fs.readFileSync(path.join(FIXTURES, 'xcresult-help-modern.txt'), 'utf8');
    const dir = tempDir();
    const outDir = path.join(dir, 'report-out');
    const called: string[][] = [];

    const runCmd: XcresultRunCmd = (argv) => {
      expect(Array.isArray(argv)).toBe(true);
      called.push(argv);
      const cmd = argv.join(' ');
      if (cmd.includes('get test-results summary')) return { exitCode: 0, stdout: JSON.stringify(summary), stderr: '' };
      if (cmd.includes('get test-results tests')) return { exitCode: 0, stdout: JSON.stringify(tests), stderr: '' };
      if (cmd.includes('export attachments')) {
        const outIdx = argv.indexOf('--output-path');
        const attOut = argv[outIdx + 1];
        fs.mkdirSync(attOut, { recursive: true });
        fs.writeFileSync(path.join(attOut, 'Screenshot-1.png'), 'PNG_FAKE_BYTES_1');
        fs.writeFileSync(path.join(attOut, 'NavDetail-log.txt'), 'NAV_DETAIL_LOG');
        const manifest = [
          {
            testIdentifier: 'WBSettingsToyUITests/ToggleTests/testTogglePersists()',
            attachments: [
              { exportedFileName: 'Screenshot-1.png', suggestedHumanReadableName: 'Failure Screenshot', isAssociatedWithFailure: true, configurationName: 'Debug', deviceName: 'iPhone 17', deviceId: 'UDID' },
            ],
          },
          {
            testIdentifier: 'WBSettingsToyUITests/NavTests/testNavDetail()',
            attachments: [
              { exportedFileName: 'NavDetail-log.txt', suggestedHumanReadableName: 'App Log', isAssociatedWithFailure: true, configurationName: 'Debug', deviceName: 'iPhone 17', deviceId: 'UDID' },
            ],
          },
        ];
        fs.writeFileSync(path.join(attOut, 'manifest.json'), JSON.stringify(manifest));
        return { exitCode: 0, stdout: '', stderr: '' };
      }
      return { exitCode: 1, stdout: '', stderr: 'unexpected command ' + cmd };
    };

    const report = await parseXcresult({ xcresultPath: path.join(dir, 'Test.xcresult'), outDir, runCmd, helpText: help });
    expect(report.total).toBe(4);
    expect(report.passed).toBe(1);
    expect(report.failed).toBe(2);
    expect(report.skipped).toBe(1);
    expect(report.failures.length).toBe(2);
    expect(report.failuresTruncated).toBe(false);

    const f0 = report.failures[0];
    expect(f0.testId).toBe('WBSettingsToyUITests/ToggleTests/testTogglePersists()');
    expect(f0.file).toBe('/work/ToyUITests/ToggleTests.swift');
    expect(f0.line).toBe(24);
    expect(Buffer.byteLength(f0.message, 'utf8')).toBeLessThanOrEqual(4096);
    expect(f0.message.startsWith('XCTAssertTrue failed - toggle_persist')).toBe(true);
    expect(f0.attachments.length).toBe(1);
    expect(f0.attachments[0].sizeBytes).toBe(Buffer.byteLength('PNG_FAKE_BYTES_1'));
    expect(f0.attachments[0].sha256).toBe(crypto.createHash('sha256').update('PNG_FAKE_BYTES_1').digest('hex'));
    expect(fs.realpathSync(f0.attachments[0].path).startsWith(fs.realpathSync(outDir) + path.sep)).toBe(true);

    const f1 = report.failures[1];
    expect(f1.testId).toBe('WBSettingsToyUITests/NavTests/testNavDetail()');
    expect(f1.message).toContain('WRONG_LABEL');
    expect(f1.attachments.length).toBe(1);

    expect(called.some((argv) => argv[1] === 'xcresulttool' && argv.includes('export') && argv.includes('attachments'))).toBe(true);
    const fullOnDisk = JSON.parse(fs.readFileSync(report.reportJsonPath, 'utf8'));
    expect(fullOnDisk.failures.length).toBe(2);
    expect(fullOnDisk.failures[0].message.length).toBeGreaterThan(500);
  });

  it('caps total returned payload bytes while keeping complete report.json on disk', async () => {
    const baseSummary = JSON.parse(fs.readFileSync(path.join(FIXTURES, 'xcresult-summary.json'), 'utf8'));
    const bigSummary = {
      ...baseSummary,
      totalTestCount: 200,
      failedTests: 200,
      passedTests: 0,
      skippedTests: 0,
      testFailures: Array.from({ length: 200 }, (_, i) => ({
        testName: `testFailure${i}()`,
        targetName: 'BigTests',
        failureText: `Assertion failed #${i}: ${'x'.repeat(5000)}`,
        testIdentifier: 5000 + i,
        testIdentifierString: `BigTests/Case${i}/testFailure${i}()`,
      })),
    };
    const runCmd: XcresultRunCmd = (argv) => {
      const cmd = argv.join(' ');
      if (cmd.includes('test-results summary')) return { exitCode: 0, stdout: JSON.stringify(bigSummary), stderr: '' };
      if (cmd.includes('test-results tests')) return { exitCode: 0, stdout: JSON.stringify({ testNodes: [] }), stderr: '' };
      if (cmd.includes('export attachments')) return { exitCode: 1, stdout: '', stderr: 'none' };
      return { exitCode: 1, stdout: '', stderr: '' };
    };
    const dir = tempDir();
    const report = await parseXcresult({ xcresultPath: '/tmp/big.xcresult', outDir: path.join(dir, 'out'), runCmd, maxTotalBytes: 16 * 1024 });
    expect(Buffer.byteLength(JSON.stringify(report), 'utf8')).toBeLessThanOrEqual(16 * 1024);
    expect(report.failuresTruncated).toBe(true);
    expect(report.omittedFailures).toBeGreaterThan(0);
    expect(report.failures.length).toBeLessThan(200);
    for (const f of report.failures) expect(Buffer.byteLength(f.message, 'utf8')).toBeLessThanOrEqual(4096);

    const onDisk = JSON.parse(fs.readFileSync(report.reportJsonPath, 'utf8'));
    expect(onDisk.failures.length).toBe(200);
    expect(onDisk.total).toBe(200);
  });
});

describe('parseXcresult legacy get object graph fallback', () => {
  it('routes legacy help to get --format json, follows testsRef and exports payloadId attachments', async () => {
    const legacyHelp = fs.readFileSync(path.join(FIXTURES, 'xcresult-help-legacy.txt'), 'utf8');
    const root = { actions: [{ actionResult: { testsRef: { id: 'REF_TESTS_1' } } }] };
    const subTree = {
      summaries: [
        {
          testableSummaries: [
            {
              tests: [
                {
                  name: 'LegacySuite',
                  subTests: [
                    {
                      name: 'testLegacyFail()',
                      testStatus: 'Failure',
                      testIdentifierString: 'LegacyTests/testLegacyFail()',
                      failureSummaries: {
                        failureSummaries: [
                          {
                            message: 'legacy assertion failed',
                            fileNameInProject: 'LegacyTests.swift',
                            lineNumber: 17,
                            attachments: [{ payloadId: 'abcdef1234567890', filename: 'screen.png' }],
                          },
                        ],
                      },
                    },
                    { name: 'testLegacyPass()', testStatus: 'Success', testIdentifierString: 'LegacyTests/testLegacyPass()' },
                  ],
                },
              ],
            },
          ],
        },
      ],
    };
    const calls: string[][] = [];
    const runCmd: XcresultRunCmd = (argv) => {
      calls.push(argv);
      const cmd = argv.join(' ');
      if (cmd.includes('export object')) {
        const outIdx = argv.indexOf('--output-path');
        fs.writeFileSync(argv[outIdx + 1], 'legacy attachment bytes');
        return { exitCode: 0, stdout: '', stderr: '' };
      }
      if (argv.includes('--id')) {
        return argv.includes('REF_TESTS_1') ? { exitCode: 0, stdout: JSON.stringify(subTree), stderr: '' } : { exitCode: 1, stdout: '', stderr: '' };
      }
      return { exitCode: 0, stdout: JSON.stringify(root), stderr: '' };
    };
    const dir = tempDir();
    const report = await parseXcresult({ xcresultPath: path.join(dir, 'legacy.xcresult'), outDir: path.join(dir, 'out'), runCmd, helpText: legacyHelp });
    expect(report.total).toBe(2);
    expect(report.passed).toBe(1);
    expect(report.failed).toBe(1);
    expect(report.failures.length).toBe(1);
    expect(report.failures[0].testId).toBe('LegacyTests/testLegacyFail()');
    expect(report.failures[0].file).toBe('LegacyTests.swift');
    expect(report.failures[0].line).toBe(17);
    expect(report.failures[0].attachments.length).toBe(1);
    expect(fs.readFileSync(report.failures[0].attachments[0].path, 'utf8')).toBe('legacy attachment bytes');
    expect(calls.some((a) => a.includes('--id') && a.includes('REF_TESTS_1'))).toBe(true);
  });
});

describe('parseIpsCrash and isAppCodeCrash', () => {
  const appBundlePath = '/Users/test/Library/Developer/CoreSimulator/Devices/UDID/data/Containers/Bundle/Application/GUID/WBSettingsToy.app';

  it('parses first-line metadata + body JSON, exception/signal/termination and faultingThread=2 app frames', () => {
    const text = fs.readFileSync(path.join(FIXTURES, 'sample-crash.ips'), 'utf8');
    const r = parseIpsCrash(text);
    expect(r.isCrash).toBe(true);
    expect(r.exceptionType).toBe('EXC_CRASH');
    expect(r.signal).toBe('SIGABRT');
    expect(r.signalNumber).toBe(6);
    expect(r.terminationReason).toContain('Abort trap: 6');
    expect(r.faultingThread).toBe(2);
    expect(r.topFrames[0].symbol).toBe('__pthread_kill');
    expect(r.bundleId).toBe('com.example.wbtoy');
    expect(r.isAppCodeCrash).toBe(true);
    expect(r.appFrameCount).toBe(3);
    expect(r.frames.some((f) => f.symbol && f.symbol.includes('ToyToggleStore.forceCrash') && f.isAppFrame)).toBe(true);

    expect(isAppCodeCrash(r.frames, appBundlePath)).toBe(true);
    expect(isAppCodeCrash(r.frames.slice(0, 3), appBundlePath)).toBe(false);
    expect(isAppCodeCrash(r.frames, '/System/Library/NonExistent.app')).toBe(false);
  });

  it('handles EXC_GUARD without signal field and rejects malformed ips', () => {
    const meta = { app_name: 'iconservicesd', bug_type: '309', incident_id: 'X1' };
    const body = {
      procName: 'iconservicesd',
      exception: { type: 'EXC_GUARD', codes: '0x12, 0x5', subtype: 'GUARD_TYPE_USER', message: 'namespc 18 reason_code 0x5' },
      termination: { flags: 518, code: 5, namespace: 'LIBSYSTEM', indicator: 'Application Triggered Fault' },
      faultingThread: 0,
      threads: [{ triggered: true, frames: [{ imageOffset: 64548, symbol: 'os_fault_with_payload', imageIndex: 1 }] }],
      usedImages: [{ path: '/usr/lib/libsystem_kernel.dylib', name: 'libsystem_kernel.dylib' }, { path: '/usr/lib/libsystem_kernel.dylib', name: 'libsystem_kernel.dylib' }],
    };
    const r = parseIpsCrash(JSON.stringify(meta) + '\n\n' + JSON.stringify(body));
    expect(r.exceptionType).toBe('EXC_GUARD');
    expect(r.signal).toBeNull();
    expect(r.terminationNamespace).toBe('LIBSYSTEM');
    expect(r.terminationCode).toBe(5);
    expect(r.isAppCodeCrash).toBe(false);

    expect(() => parseIpsCrash('not a json line\n{}')).toThrow();
  });
});
