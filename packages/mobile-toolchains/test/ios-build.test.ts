import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { buildIosSimulatorInvocation } from '../src/ios/build.js';
import { testIosInvocation } from '../src/ios/test.js';
import { verifyAppBundleFresh, assertAppBundleFresh, parseXmlPlist, parseBuildSettingsAppPath, computeDirectoryDigest } from '../src/ios/artifacts.js';

const dirs: string[] = [];
afterEach(() => {
  const tmpReal = fs.realpathSync(os.tmpdir());
  while (dirs.length) {
    const d = dirs.pop()!;
    if (!fs.existsSync(d)) continue;
    const real = fs.realpathSync(d);
    if (real.startsWith(tmpReal + path.sep) && path.basename(real).startsWith('wb-ios-bld-')) fs.rmSync(real, { recursive: true, force: true });
  }
});

function tempDir(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-ios-bld-'));
  dirs.push(d);
  return d;
}

function profileFixture() {
  return {
    version: 1 as const,
    ios: {
      enabled: true,
      workspace: 'My App Workspace.xcworkspace',
      scheme: 'My App Scheme',
      configuration: 'Debug',
      bundleId: 'com.example.wbtoy',
    },
  };
}

describe('buildIosSimulatorInvocation', () => {
  it('keeps space-containing scheme/workspace paths as single argv elements with simulator destination and no personal signing team', () => {
    const dir = tempDir();
    const inv = buildIosSimulatorInvocation({
      profile: profileFixture(),
      worktreePath: dir,
      derivedDataPath: path.join(dir, 'Derived Data'),
      udid: 'ABCD1234-EFGH-5678',
      treeHash: 'treehash123',
      extraArgs: ['CODE_SIGNING_ALLOWED=NO'],
    });
    expect(inv.argv).toContain('My App Workspace.xcworkspace');
    expect(inv.argv).toContain('My App Scheme');
    expect(inv.argv.filter((x) => x === 'My App Scheme').length).toBe(1);
    expect(inv.argv[inv.argv.indexOf('-destination') + 1]).toBe('platform=iOS Simulator,id=ABCD1234-EFGH-5678');
    expect(inv.argv[inv.argv.indexOf('-derivedDataPath') + 1]).toBe(path.join(dir, 'Derived Data'));
    expect(inv.argv).toContain('build');
    expect(inv.argv.some((a) => a.startsWith('DEVELOPMENT_TEAM'))).toBe(false);
    expect(inv.argv.some((a) => a.includes('iphoneos'))).toBe(false);
    expect(inv.cwd).toBe(dir);
    expect(inv.expectedArtifacts[0]).toBe(path.join(dir, 'Derived Data', 'Build', 'Products', 'Debug-iphonesimulator', 'My App Scheme.app'));
    expect(inv.treeHash).toBe('treehash123');
  });
});

describe('testIosInvocation resultBundlePath freshness and structured test selection', () => {
  it('throws when resultBundlePath already exists and never reuses stale bundles', () => {
    const dir = tempDir();
    const existing = path.join(dir, 'already.xcresult');
    fs.mkdirSync(existing);
    expect(() => testIosInvocation({
      profile: profileFixture(),
      worktreePath: dir,
      derivedDataPath: path.join(dir, 'dd'),
      udid: 'UDID-1',
      resultBundlePath: existing,
    })).toThrow(/resultBundlePath already exists/);

    fs.writeFileSync(path.join(dir, 'existing-file.xcresult'), 'file');
    expect(() => testIosInvocation({
      profile: profileFixture(),
      worktreePath: dir,
      derivedDataPath: path.join(dir, 'dd'),
      udid: 'UDID-1',
      resultBundlePath: 'existing-file.xcresult',
    })).toThrow();
  });

  it('emits validated -only-testing elements and rejects shell metacharacters', () => {
    const dir = tempDir();
    const rb = path.join(dir, 'fresh-results.xcresult');
    const inv = testIosInvocation({
      profile: profileFixture(),
      worktreePath: dir,
      derivedDataPath: path.join(dir, 'dd'),
      udid: 'UDID-1',
      resultBundlePath: rb,
      onlyTesting: ['ToyTests/ToggleTests/testPersists()'],
      skipTesting: ['ToyTests/SlowTests'],
      extraArgs: ['-quiet'],
    });
    expect(inv.argv).toContain('-only-testing:ToyTests/ToggleTests/testPersists()');
    expect(inv.argv).toContain('-skip-testing:ToyTests/SlowTests');
    expect(inv.expectedArtifacts).toEqual([rb]);
    expect(inv.argv[inv.argv.indexOf('-resultBundlePath') + 1]).toBe(rb);
    expect(fs.existsSync(rb)).toBe(false);

    expect(() => testIosInvocation({
      profile: profileFixture(),
      worktreePath: dir,
      derivedDataPath: path.join(dir, 'dd'),
      udid: 'UDID-1',
      resultBundlePath: path.join(dir, 'rb2.xcresult'),
      onlyTesting: ['ToyTests; rm -rf /'],
    })).toThrow(/invalid -only-testing/);
  });
});

describe('verifyAppBundleFresh freshness, bundleId and content digest', () => {
  function writeToyApp(appPath: string, bundleId: string, marker: string) {
    fs.mkdirSync(appPath, { recursive: true });
    fs.writeFileSync(path.join(appPath, 'Info.plist'), `<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>${bundleId}</string><key>CFBundleExecutable</key><string>ToyApp</string></dict></plist>`);
    fs.writeFileSync(path.join(appPath, 'ToyApp'), marker);
  }

  it('rejects stale .app built before build start and accepts freshly written bundle with matching content hash', () => {
    const dir = tempDir();
    const appPath = path.join(dir, 'Toy.app');
    writeToyApp(appPath, 'com.example.wbtoy', 'binary-v1');

    const pastSec = (Date.now() - 60_000) / 1000;
    for (const f of fs.readdirSync(appPath)) fs.utimesSync(path.join(appPath, f), pastSec, pastSec);
    fs.utimesSync(appPath, pastSec, pastSec);

    const startMs = Date.now() - 1000;
    const stale = verifyAppBundleFresh({ appPath, builtAfterMs: startMs, expectedBundleId: 'com.example.wbtoy' });
    expect(stale.ok).toBe(false);
    expect(stale.reason).toMatch(/not_fresh/);
    expect(() => assertAppBundleFresh({ appPath, builtAfterMs: startMs })).toThrow();

    const future = new Date(Date.now() + 5000);
    for (const f of fs.readdirSync(appPath)) fs.utimesSync(path.join(appPath, f), future, future);
    fs.utimesSync(appPath, future, future);
    const fresh = verifyAppBundleFresh({ appPath, builtAfterMs: startMs, expectedBundleId: 'com.example.wbtoy' });
    expect(fresh.ok).toBe(true);
    expect(fresh.bundleId).toBe('com.example.wbtoy');
    expect(fresh.contentSha256).toMatch(/^[0-9a-f]{64}$/);

    const wrongId = verifyAppBundleFresh({ appPath, builtAfterMs: startMs, expectedBundleId: 'com.other.app' });
    expect(wrongId.ok).toBe(false);
    expect(wrongId.reason).toMatch(/bundle_id_mismatch/);

    const beforeDigest = computeDirectoryDigest(appPath).contentSha256;
    fs.writeFileSync(path.join(appPath, 'ToyApp'), 'binary-v2');
    expect(computeDirectoryDigest(appPath).contentSha256).not.toBe(beforeDigest);
  });

  it('parseXmlPlist and parseBuildSettingsAppPath parse XML types and showBuildSettings JSON', () => {
    const parsed = parseXmlPlist('<?xml version="1.0"?><plist version="1.0"><dict><key>n</key><integer>42</integer><key>b</key><true/><key>arr</key><array><string>a&amp;b</string></array></dict></plist>') as Record<string, unknown>;
    expect(parsed.n).toBe(42);
    expect(parsed.b).toBe(true);
    expect(parsed.arr).toEqual(['a&b']);
    const app = parseBuildSettingsAppPath(JSON.stringify([{ buildSettings: { TARGET_BUILD_DIR: '/tmp/dd/Debug-iphonesimulator', WRAPPER_NAME: 'WBSettingsToy.app' } }]));
    expect(app).toBe('/tmp/dd/Debug-iphonesimulator/WBSettingsToy.app');
  });
});
