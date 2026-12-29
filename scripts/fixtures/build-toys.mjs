#!/usr/bin/env node
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import { fileURLToPath } from 'node:url';

const REPO_ROOT = fileURLToPath(new URL('../..', import.meta.url));
const IOS_DIR = path.join(REPO_ROOT, 'test-e2e', 'fixtures', 'toy-ios-app');
const ANDROID_DIR = path.join(REPO_ROOT, 'test-e2e', 'fixtures', 'toy-android-app');
const IOS_PROJECT = path.join(IOS_DIR, 'WBSettingsToy.xcodeproj');
const IOS_SCHEME = 'WBSettingsToy';
const IOS_BUNDLE_ID = 'com.example.wbtoy';
const ANDROID_APPLICATION_ID = 'com.example.wbtoy';
const ANDROID_LAUNCH_ACTIVITY = 'com.example.wbtoy/.MainActivity';

function sha256File(filePath) {
  const buf = fs.readFileSync(filePath);
  return crypto.createHash('sha256').update(buf).digest('hex');
}

function runCmd(argv, opts = {}) {
  const res = spawnSync(argv[0], argv.slice(1), {
    encoding: 'utf8',
    cwd: opts.cwd ?? REPO_ROOT,
    env: { ...process.env, ...opts.env },
    maxBuffer: 64 * 1024 * 1024,
    timeout: opts.timeoutMs ?? 600_000,
    shell: false,
  });
  return {
    status: res.status ?? 1,
    signal: res.signal ?? null,
    stdout: res.stdout ?? '',
    stderr: res.stderr ?? '',
    error: res.error ? String(res.error.message || res.error) : null,
  };
}

function safeCleanInsideFixture(fixtureDir, relSubPath) {
  const fixtureReal = fs.realpathSync(fixtureDir);
  const target = path.resolve(fixtureDir, relSubPath);
  const parentReal = fs.realpathSync(path.dirname(target));
  const targetRealCandidate = fs.existsSync(target) ? fs.realpathSync(target) : path.join(parentReal, path.basename(target));
  if (!targetRealCandidate.startsWith(fixtureReal + path.sep)) {
    throw new Error(`Refusing to clean outside fixture root: ${targetRealCandidate}`);
  }
  if (targetRealCandidate === fixtureReal || path.basename(targetRealCandidate).length < 2) {
    throw new Error(`Refusing unsafe clean target: ${targetRealCandidate}`);
  }
  if (fs.existsSync(targetRealCandidate)) {
    fs.rmSync(targetRealCandidate, { recursive: true, force: true });
    return targetRealCandidate;
  }
  return null;
}

function resolveAndroidSdk() {
  const candidates = [
    process.env.ANDROID_HOME,
    process.env.ANDROID_SDK_ROOT,
    path.join(os.homedir(), 'Library', 'Android', 'sdk'),
  ].filter(Boolean);
  for (const c of candidates) {
    if (fs.existsSync(path.join(c, 'platforms'))) return c;
  }
  return candidates[0] ?? null;
}

function resolveJavaHome() {
  const envHome = process.env.JAVA_HOME;
  if (envHome && fs.existsSync(path.join(envHome, 'bin', 'java'))) return envHome;

  // Prefer JDK 21 cached by Gradle toolchains if present (works for AGP 9 and Gradle 9).
  const jdksDir = path.join(os.homedir(), '.gradle', 'jdks');
  if (fs.existsSync(jdksDir)) {
    for (const entry of fs.readdirSync(jdksDir).sort()) {
      if (!entry.startsWith('eclipse_adoptium-21') && !entry.startsWith('jdk-21')) continue;
      const base = path.join(jdksDir, entry);
      const cand1 = path.join(base, 'Contents', 'Home');
      const cand2 = base;
      if (fs.existsSync(path.join(cand1, 'bin', 'java'))) return cand1;
      if (fs.existsSync(path.join(cand2, 'bin', 'java'))) return cand2;
    }
  }
  return null;
}

function gradleWrapperDistHash(distributionUrl) {
  const digest = crypto.createHash('md5').update(distributionUrl, 'utf8').digest();
  let n = BigInt('0x' + digest.toString('hex'));
  const digits = '0123456789abcdefghijklmnopqrstuvwxyz';
  let s = '';
  while (n > 0n) {
    const r = Number(n % 36n);
    s = digits[r] + s;
    n = n / 36n;
  }
  return s || '0';
}

function readGradleDistributionInfo() {
  const propsPath = path.join(ANDROID_DIR, 'gradle', 'wrapper', 'gradle-wrapper.properties');
  const text = fs.readFileSync(propsPath, 'utf8');
  const m = /^distributionUrl\s*=\s*(.+)$/m.exec(text);
  const rawUrl = m ? m[1].trim().replace(/\\:/g, ':') : 'https://services.gradle.org/distributions/gradle-9.5.0-bin.zip';
  const hash = gradleWrapperDistHash(rawUrl);
  const zipName = rawUrl.split('/').pop() ?? 'gradle-9.5.0-bin.zip';
  const fullDistDirName = zipName.replace(/\.zip$/, '');
  const distRoot = path.join(os.homedir(), '.gradle', 'wrapper', 'dists', fullDistDirName, hash);
  const unzippedName = fullDistDirName.replace(/-(bin|all)$/, '');
  return { rawUrl, hash, distRoot, unzippedPath: path.join(distRoot, unzippedName) };
}

function checkIosPrereq() {
  const xcodebuild = runCmd(['xcodebuild', '-version'], { timeoutMs: 30_000 });
  const versionText = xcodebuild.status === 0 ? `${xcodebuild.stdout} ${xcodebuild.stderr}`.trim().replace(/\s+/g, ' ') : null;
  let schemes = [];
  let targets = [];
  let listOk = false;
  if (fs.existsSync(IOS_PROJECT)) {
    const lst = runCmd(['xcodebuild', '-list', '-json', '-project', IOS_PROJECT], { timeoutMs: 60_000 });
    if (lst.status === 0) {
      try {
        const parsed = JSON.parse(lst.stdout);
        const proj = parsed.project ?? parsed.workspace ?? {};
        schemes = Array.isArray(proj.schemes) ? proj.schemes : [];
        targets = Array.isArray(proj.targets) ? proj.targets : [];
        listOk = true;
      } catch {
        listOk = false;
      }
    }
  }
  return {
    ok: xcodebuild.status === 0 && listOk && schemes.includes(IOS_SCHEME),
    xcodebuildVersion: versionText,
    listParses: listOk,
    schemes,
    targets,
    schemePresent: schemes.includes(IOS_SCHEME),
    projectPath: IOS_PROJECT,
  };
}

function checkAndroidPrereq() {
  const javaRes = runCmd(['java', '-version'], { timeoutMs: 30_000 });
  const javaText = `${javaRes.stderr} ${javaRes.stdout}`.trim().split('\n')[0] ?? '';
  const sdkDir = resolveAndroidSdk();
  const platforms = sdkDir && fs.existsSync(path.join(sdkDir, 'platforms'))
    ? fs.readdirSync(path.join(sdkDir, 'platforms')).filter((d) => d.startsWith('android-'))
    : [];
  const gradlePropsText = fs.readFileSync(path.join(ANDROID_DIR, 'gradle', 'wrapper', 'gradle-wrapper.properties'), 'utf8');
  const wrapperJar = path.join(ANDROID_DIR, 'gradle', 'wrapper', 'gradle-wrapper.jar');
  const distInfo = readGradleDistributionInfo();
  const wrapperCached = fs.existsSync(distInfo.unzippedPath)
    && (fs.existsSync(path.join(distInfo.unzippedPath, 'bin', 'gradle'))
      || (fs.existsSync(distInfo.distRoot) && fs.readdirSync(distInfo.distRoot).some((n) => fs.existsSync(path.join(distInfo.distRoot, n, 'bin', 'gradle')))));

  const rootGradleText = fs.readFileSync(path.join(ANDROID_DIR, 'build.gradle'), 'utf8');
  const agpMatch = /com\.android\.application'\s+version\s+'([^']+)'/.exec(rootGradleText);
  const agpVersion = agpMatch ? agpMatch[1] : null;
  const agpCacheDir = agpVersion ? path.join(os.homedir(), '.gradle', 'caches', 'modules-2', 'files-2.1', 'com.android.tools.build', 'gradle', agpVersion) : null;
  const agpCached = Boolean(agpCacheDir && fs.existsSync(agpCacheDir));

  return {
    ok: javaRes.status === 0 && Boolean(sdkDir && platforms.length > 0) && fs.existsSync(wrapperJar) && wrapperCached && agpCached,
    javaVersion: javaText,
    javaHomeUsed: resolveJavaHome() ?? process.env.JAVA_HOME ?? 'PATH java',
    sdkDir,
    sdkPlatforms: platforms,
    wrapperJarPresent: fs.existsSync(wrapperJar),
    wrapperDistributionUrl: distInfo.rawUrl,
    wrapperDistCached: wrapperCached,
    agpVersion,
    agpCached,
    gradlePropsReadable: gradlePropsText.includes('distributionUrl'),
  };
}

function writeLocalProperties(sdkDir) {
  const escaped = sdkDir.replace(/\\/g, '\\\\').replace(/:/g, '\\:');
  fs.writeFileSync(path.join(ANDROID_DIR, 'local.properties'), `sdk.dir=${escaped}\n`, 'utf8');
}

export function buildIos(opts = {}) {
  fs.mkdirSync(path.join(IOS_DIR, 'build'), { recursive: true });
  const derivedDataPath = path.join(IOS_DIR, 'build', 'DerivedData');
  const logPath = path.join(IOS_DIR, 'build', 'xcodebuild.log');

  const list = runCmd(['xcodebuild', '-list', '-json', '-project', IOS_PROJECT], { timeoutMs: 60_000 });
  if (list.status !== 0) {
    throw new Error(`xcodebuild -list failed (${list.status}): ${list.stderr || list.stdout}`);
  }
  const parsedList = JSON.parse(list.stdout);
  const schemes = parsedList.project?.schemes ?? [];
  if (!schemes.includes(IOS_SCHEME)) {
    throw new Error(`Scheme ${IOS_SCHEME} not found in xcodebuild -list: ${JSON.stringify(schemes)}`);
  }

  // Only compile for generic iOS Simulator destination, never boot simulator, never sign, DerivedData inside fixture.
  const build = runCmd([
    'xcodebuild',
    '-project', IOS_PROJECT,
    '-scheme', IOS_SCHEME,
    '-configuration', 'Debug',
    '-sdk', 'iphonesimulator',
    '-destination', 'generic/platform=iOS Simulator',
    '-derivedDataPath', derivedDataPath,
    'CODE_SIGNING_ALLOWED=NO',
    'build',
  ], { timeoutMs: opts.timeoutMs ?? 900_000 });

  fs.writeFileSync(logPath, build.stdout + '\n--- STDERR ---\n' + build.stderr, 'utf8');
  if (build.status !== 0) {
    const tail = (build.stderr || build.stdout).slice(-3000);
    throw new Error(`xcodebuild build failed with exit ${build.status} (log: ${logPath}):\n${tail}`);
  }

  const appPath = path.join(derivedDataPath, 'Build', 'Products', 'Debug-iphonesimulator', `${IOS_SCHEME}.app`);
  const binPath = path.join(appPath, IOS_SCHEME);
  if (!fs.existsSync(appPath) || !fs.existsSync(binPath)) {
    throw new Error(`Expected built .app not found at ${appPath}`);
  }
  const binarySha256 = sha256File(binPath);

  return {
    ok: true,
    platform: 'ios',
    scheme: IOS_SCHEME,
    bundleId: IOS_BUNDLE_ID,
    appPath,
    appBundlePath: appPath,
    binarySha256,
    buildArtifactSha256: binarySha256,
    destination: 'generic/platform=iOS Simulator',
    codeSigningAllowed: false,
    simulatorBooted: false,
    injectBugs: ['none', 'toggle_not_saved', 'label_wrong'],
    launchArgExample: ['-InjectBug', 'toggle_not_saved'],
    logPath,
  };
}

export function buildAndroid(opts = {}) {
  const sdkDir = resolveAndroidSdk();
  if (!sdkDir || !fs.existsSync(sdkDir)) {
    throw new Error(`Android SDK not found (ANDROID_HOME=${process.env.ANDROID_HOME ?? 'unset'}); run --check-prereq for details`);
  }
  writeLocalProperties(sdkDir);

  fs.mkdirSync(path.join(ANDROID_DIR, 'build'), { recursive: true });
  const logPath = path.join(ANDROID_DIR, 'build', 'gradle-build.log');
  const gradlew = path.join(ANDROID_DIR, 'gradlew');
  fs.chmodSync(gradlew, 0o755);

  const javaHome = resolveJavaHome();
  const env = {
    ANDROID_HOME: sdkDir,
    ANDROID_SDK_ROOT: sdkDir,
  };
  if (javaHome) env.JAVA_HOME = javaHome;

  const baseArgs = ['--no-daemon', '--console=plain', '-p', ANDROID_DIR, ':app:assembleDebug'];
  let usedOffline = true;
  let run = runCmd([gradlew, '--offline', ...baseArgs], { cwd: ANDROID_DIR, env, timeoutMs: opts.timeoutMs ?? 900_000 });
  if (run.status !== 0) {
    usedOffline = false;
    run = runCmd([gradlew, ...baseArgs], { cwd: ANDROID_DIR, env, timeoutMs: opts.timeoutMs ?? 900_000 });
  }

  fs.writeFileSync(logPath, run.stdout + '\n--- STDERR ---\n' + run.stderr, 'utf8');
  if (run.status !== 0) {
    throw new Error(`Gradle assembleDebug failed with exit ${run.status} (log: ${logPath}):\n${(run.stderr || run.stdout).slice(-3500)}`);
  }

  const apkPath = path.join(ANDROID_DIR, 'app', 'build', 'outputs', 'apk', 'debug', 'app-debug.apk');
  if (!fs.existsSync(apkPath)) throw new Error(`APK not found at expected path ${apkPath}`);
  const apkSha = sha256File(apkPath);

  return {
    ok: true,
    platform: 'android',
    apkPath,
    sha256: apkSha,
    apkSha256: apkSha,
    buildArtifactSha256: apkSha,
    applicationId: ANDROID_APPLICATION_ID,
    bundleId: ANDROID_APPLICATION_ID,
    launchActivity: ANDROID_LAUNCH_ACTIVITY,
    usedOffline,
    injectBugs: ['none', 'toggle_not_saved', 'label_wrong'],
    intentExtraExample: ['--es', 'injectBug', 'toggle_not_saved'],
    logPath,
  };
}

function cleanAll() {
  const removed = [];
  for (const [dir, subs] of [
    [IOS_DIR, ['build']],
    [ANDROID_DIR, ['build', 'app/build', '.gradle']],
  ]) {
    for (const sub of subs) {
      const r = safeCleanInsideFixture(dir, sub);
      if (r) removed.push(r);
    }
  }
  return { ok: true, cleaned: removed, scope: 'fixture build/derivedData only' };
}

function parseFlags(argv) {
  const f = { checkPrereq: false, ios: false, android: false, clean: false, strict: false, help: false };
  for (const a of argv) {
    if (a === '--check-prereq') f.checkPrereq = true;
    else if (a === '--ios') f.ios = true;
    else if (a === '--android') f.android = true;
    else if (a === '--clean') f.clean = true;
    else if (a === '--strict') f.strict = true;
    else if (a === '--help' || a === '-h') f.help = true;
  }
  return f;
}

function main() {
  const flags = parseFlags(process.argv.slice(2));
  if (flags.help || (!flags.checkPrereq && !flags.ios && !flags.android && !flags.clean)) {
    console.log(JSON.stringify({
      ok: !flags.help,
      usage: 'node scripts/fixtures/build-toys.mjs [--check-prereq] [--ios] [--android] [--clean]',
      flags: ['--check-prereq', '--ios', '--android', '--clean'],
    }, null, 2));
    process.exitCode = flags.help ? 0 : 2;
    return;
  }

  const out = {};
  if (flags.clean) {
    Object.assign(out, cleanAll());
  }
  if (flags.checkPrereq) {
    const ios = checkIosPrereq();
    const android = checkAndroidPrereq();
    out.checkPrereq = { ok: ios.ok && android.ok, ios, android };
    if (flags.strict && !out.checkPrereq.ok) {
      console.log(JSON.stringify(out, null, 2));
      process.exitCode = 1;
      return;
    }
  }
  try {
    if (flags.ios) out.ios = buildIos();
    if (flags.android) out.android = buildAndroid();
  } catch (err) {
    out.ok = false;
    out.error = err instanceof Error ? err.message : String(err);
    console.log(JSON.stringify(out, null, 2));
    process.exitCode = 1;
    return;
  }

  if (!flags.checkPrereq && !flags.ios && !flags.android) out.ok = true;
  else if (!flags.checkPrereq || (flags.ios || flags.android)) {
    out.ok = (!flags.ios || Boolean(out.ios?.ok)) && (!flags.android || Boolean(out.android?.ok));
  }

  if (!out.ios && !out.android) {
    console.log(JSON.stringify(out, null, 2));
  } else if (out.ios && out.android) {
    console.log(JSON.stringify(out, null, 2));
  } else {
    // Single platform build requested: print top-level JSON with artifact path directly accessible plus nested detail.
    const p = out.ios ? out.ios : out.android;
    console.log(JSON.stringify({ ...out, ...p }, null, 2));
  }
}

const invokedDirectly = process.argv[1] && path.resolve(process.argv[1]) === path.resolve(fileURLToPath(import.meta.url));
if (invokedDirectly) main();
