import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import type { ChildProcess } from 'node:child_process';
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { afterEach, describe, expect, it } from 'vitest';
import { buildGradleInvocation, variantTaskNames, deriveVariantTasks } from '../src/android/gradle.js';
import { parseJunitXml } from '../src/android/junit.js';
import {
  extractLogcatCrashSegments,
  startLogcatCollector,
  buildAdbInstallArgv,
  buildAdbLogcatArgv,
  parseApkBadging,
} from '../src/android/apk-logcat.js';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const FIXTURES = path.resolve(HERE, '..', 'fixtures-android');
const dirs: string[] = [];
const liveChildren = new Set<ChildProcess>();

afterEach(() => {
  for (const c of liveChildren) {
    try { c.kill('SIGKILL'); } catch { /* gone */ }
  }
  liveChildren.clear();
  const tmpReal = fs.realpathSync(os.tmpdir());
  while (dirs.length) {
    const d = dirs.pop()!;
    if (!fs.existsSync(d)) continue;
    const real = fs.realpathSync(d);
    if (real.startsWith(tmpReal + path.sep) && path.basename(real).startsWith('wb-and-')) fs.rmSync(real, { recursive: true, force: true });
  }
});

describe('Gradle variant derivation & invocation builder', () => {
  it('derives assemble<Variant> and test<Variant>UnitTest task names with capitalization', () => {
    expect(deriveVariantTasks('debug')).toEqual({ variantName: 'debug', assembleTask: 'assembleDebug', unitTestTask: 'testDebugUnitTest' });
    expect(variantTaskNames(':app', 'internalDebug')).toEqual([':app:assembleInternalDebug', ':app:testInternalDebugUnitTest']);
    expect(variantTaskNames('app', 'freeRelease')).toEqual([':app:assembleFreeRelease', ':app:testFreeReleaseUnitTest']);
  });

  it('buildGradleInvocation includes --console=plain and bounded workers and rejects shell metacharacters', () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-and-'));
    dirs.push(dir);
    const inv = buildGradleInvocation({
      wrapperPath: './gradlew',
      module: ':app',
      taskNames: ['assembleInternalDebug', 'testInternalDebugUnitTest'],
      worktreePath: dir,
      maxWorkers: 99,
      treeHash: 'tree123',
    });
    expect(inv.argv[0]).toBe('./gradlew');
    expect(inv.argv).toContain(':app:assembleInternalDebug');
    expect(inv.argv).toContain(':app:testInternalDebugUnitTest');
    expect(inv.argv).toContain('--console=plain');
    expect(inv.argv).toContain('-Dorg.gradle.workers.max=16');
    expect(inv.argv.every((x) => typeof x === 'string' && !x.includes('&&'))).toBe(true);
    expect(inv.cwd).toBe(dir);

    for (const bad of ['assembleDebug && rm -rf /', 'assemble;id', ':app:assemble $(whoami)', '--init-script=/tmp/evil.gradle', 'foo|bar', '-q']) {
      expect(() => buildGradleInvocation({ wrapperPath: './gradlew', module: ':app', taskNames: [bad], worktreePath: dir })).toThrow();
    }
  });
});

describe('parseJunitXml with fast-xml-parser', () => {
  it('parses failure and error separately with CDATA stack, nested properties and skipped cases', () => {
    const xml = fs.readFileSync(path.join(FIXTURES, 'sample-junit.xml'), 'utf8');
    const r = parseJunitXml(xml);
    expect(r.total).toBe(4);
    expect(r.failures).toBe(1);
    expect(r.errors).toBe(1);
    expect(r.skipped).toBe(1);
    expect(r.passed).toBe(1);
    expect(r.failureItems.length).toBe(1);
    expect(r.failureItems[0].name).toBe('togglePersistsUnit');
    expect(r.failureItems[0].classname).toBe('com.example.wbtoy.SettingsUnitTest');
    expect(r.failureItems[0].message).toBe('expected:<true> but was:<false>');
    expect(r.failureItems[0].stackTrace).toContain('SettingsUnitTest.kt:42');
    expect(r.errorItems.length).toBe(1);
    expect(r.errorItems[0].type).toBe('error');
    expect(r.errorItems[0].stackTrace).toContain('NullPointerException');

    const capped = parseJunitXml(xml, { maxStackBytes: 64 });
    expect(Buffer.byteLength(capped.failureItems[0].stackTrace, 'utf8')).toBeLessThanOrEqual(64);

    expect(() => parseJunitXml('<testsuite><unclosed></testsuite>')).toThrow();
  });
});

describe('APK badging and safe adb argv discipline', () => {
  it('parses aapt badging output and always puts -s <serial> on adb commands', () => {
    const badging = [
      "package: name='com.example.wbtoy' versionCode='7' versionName='1.2.0' platformBuildVersionName='16'",
      "sdkVersion:'26'",
      "targetSdkVersion:'35'",
      "launchable-activity: name='com.example.wbtoy.MainActivity'  label='WBSettingsToy' icon=''",
    ].join('\n');
    const info = parseApkBadging(badging);
    expect(info.packageName).toBe('com.example.wbtoy');
    expect(info.versionCode).toBe('7');
    expect(info.versionName).toBe('1.2.0');
    expect(info.launchableActivity).toBe('com.example.wbtoy.MainActivity');

    const inst = buildAdbInstallArgv({ serial: 'emulator-5556', apkPath: '/tmp/toy.apk' });
    expect(inst).toEqual(['adb', '-s', 'emulator-5556', 'install', '-r', '/tmp/toy.apk']);
    expect(buildAdbLogcatArgv({ serial: 'emulator-5556', pid: 123 })).toEqual(['adb', '-s', 'emulator-5556', 'logcat', '-v', 'threadtime', '--pid=123']);
    expect(() => buildAdbInstallArgv({ serial: '', apkPath: '/tmp/toy.apk' })).toThrow();

    const src = fs.readFileSync(path.resolve(HERE, '../src/android/apk-logcat.ts'), 'utf8');
    expect(src.includes("'-c'")).toBe(false);
  });
});

describe('logcat crash segment extraction and collector PID tracking', () => {
  it('splits FATAL EXCEPTION blocks cleanly from neighboring logs and ANRs', () => {
    const text = fs.readFileSync(path.join(FIXTURES, 'sample-logcat.txt'), 'utf8');
    const segs = extractLogcatCrashSegments(text);
    const fatal = segs.filter((s) => s.kind === 'fatal_exception');
    expect(fatal.length).toBe(2);
    expect(fatal[0].packageName).toBe('com.example.wbtoy');
    expect(fatal[0].exceptionType).toBe('java.lang.AssertionError');
    expect(fatal[0].text).toContain('ToggleStore.kt:31');
    expect(fatal[0].text).toContain('... 5 more');
    expect(fatal[0].text).not.toContain('WindowManager: Relayout');
    expect(fatal[0].text).not.toContain('com.other.app');
    expect(fatal[1].packageName).toBe('com.other.app');
    expect(fatal[1].exceptionType).toBe('java.lang.NullPointerException');

    const anrs = segs.filter((s) => s.kind === 'anr');
    expect(anrs.length).toBe(1);
    expect(anrs[0].packageName).toBe('com.example.wbtoy');
  });

  it('startLogcatCollector tracks pidof PID changes, uses adb -s serial on every call and never clears buffer', async () => {
    const serial = 'emulator-5599';
    const pkg = 'com.example.wbtoy';
    const execArgvs: string[][] = [];
    const spawnArgvs: string[][] = [];
    let pidQueryCount = 0;

    const execImpl = async (argv: string[]) => {
      execArgvs.push(argv);
      pidQueryCount += 1;
      const pid = pidQueryCount >= 2 ? '4333' : '4321';
      return { exitCode: 0, stdout: pid + '\n', stderr: '' };
    };

    const nodeScript = `
      process.on('SIGTERM', () => process.exit(0));
      process.stdout.write('12-29 10:00:10.000  4321  4321 E AndroidRuntime: FATAL EXCEPTION: main\\n');
      process.stdout.write('12-29 10:00:10.001  4321  4321 E AndroidRuntime: Process: ${pkg}, PID: 4321\\n');
      process.stdout.write('12-29 10:00:10.002  4321  4321 E AndroidRuntime: java.lang.RuntimeException: injected collector crash\\n');
      process.stdout.write('12-29 10:00:10.003  4321  4321 E AndroidRuntime: \\tat com.example.wbtoy.Foo.bar(Foo.kt:9)\\n');
      process.stdout.write('12-29 10:00:10.004  4321  4321 I ToyTag: after crash log line\\n');
      setInterval(() => {}, 1000);
    `;

    const spawnImpl = (argv: string[]): ChildProcess => {
      spawnArgvs.push(argv);
      // Simulate `adb` binary with a local harmless Node script while preserving recorded argv for assertions.
      const c = spawn(process.execPath, ['-e', nodeScript], { stdio: ['ignore', 'pipe', 'pipe'] });
      liveChildren.add(c);
      c.once('exit', () => liveChildren.delete(c));
      return c;
    };

    const handle = startLogcatCollector({
      adbPath: 'adb',
      serial,
      packageName: pkg,
      durationMs: 1200,
      pidPollIntervalMs: 180,
      execImpl,
      spawnImpl,
    });

    const res = await handle.done;
    expect(res.ok).toBe(true);
    expect(res.lastPid).toBe(4333);
    expect(res.pidChanges).toBeGreaterThanOrEqual(1);
    expect(res.crashes.some((c) => c.kind === 'fatal_exception' && c.text.includes('injected collector crash'))).toBe(true);

    expect(spawnArgvs.length).toBeGreaterThanOrEqual(2);
    expect(spawnArgvs.some((argv) => argv.some((a) => a === '--pid=4333'))).toBe(true);
    for (const argv of [...spawnArgvs, ...execArgvs]) {
      expect(argv[0]).toBe('adb');
      expect(argv[1]).toBe('-s');
      expect(argv[2]).toBe(serial);
      expect(argv).not.toContain('install');
      expect(argv).not.toContain('-c');
    }
    expect(liveChildren.size).toBe(0);
  }, 15_000);
});
