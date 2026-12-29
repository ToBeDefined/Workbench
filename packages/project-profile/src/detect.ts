import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { execFile } from 'node:child_process';
import { ProjectProfileSchema } from '@wb/contracts/verification';
import type { ProjectProfile } from '@wb/contracts/verification';

export type ExecRunnerFn = (argv: string[], opts: { cwd: string; timeoutMs: number }) => Promise<{ exitCode: number; stdout: string; stderr: string }>;
export type ExecRunner = ExecRunnerFn | { run(argv: string[], opts: { cwd: string; timeoutMs: number }): Promise<{ exitCode: number; stdout: string; stderr: string }> };

export interface XcodeDetectionInfo {
  workspace?: string | undefined;
  project?: string | undefined;
  name: string;
  schemes: string[];
  targets: string[];
  configurations: string[];
  error?: string | undefined;
}

export interface GradleDetectionInfo {
  settingsFile?: string | undefined;
  modules: string[];
  flavors: string[];
  gradleWrapper: string;
  wrapperExists: boolean;
}

export interface DetectedProject {
  repoRoot: string;
  fingerprint: string;
  cached: boolean;
  xcode: XcodeDetectionInfo | null;
  gradle: GradleDetectionInfo | null;
  packageScripts: string[];
  suggestedProfile: ProjectProfile;
}

export interface DetectProjectOptions {
  repoRoot: string;
  runner?: ExecRunner;
  cacheDir?: string;
  cache?: Map<string, DetectedProject>;
  allowGradleProbe?: boolean;
}

const moduleCache = new Map<string, DetectedProject>();

function defaultExecRunner(): ExecRunnerFn {
  return (argv, opts) =>
    new Promise((resolve) => {
      execFile(argv[0], argv.slice(1), {
        cwd: opts.cwd,
        timeout: opts.timeoutMs,
        maxBuffer: 8 * 1024 * 1024,
        shell: false,
        windowsHide: true,
      }, (err, stdout, stderr) => {
        if (!err) {
          resolve({ exitCode: 0, stdout: String(stdout), stderr: String(stderr) });
          return;
        }
        const e = err as Error & { code?: number | string; stdout?: string; stderr?: string };
        const code = typeof e.code === 'number' ? e.code : 1;
        resolve({ exitCode: code, stdout: String(e.stdout ?? stdout ?? ''), stderr: String(e.stderr ?? stderr ?? '').slice(-4000) });
      });
    });
}

function runVia(runner: ExecRunner | undefined, argv: string[], cwd: string, timeoutMs: number): Promise<{ exitCode: number; stdout: string; stderr: string }> {
  const r = runner ?? defaultExecRunner();
  if (typeof r === 'function') return r(argv, { cwd, timeoutMs });
  return r.run(argv, { cwd, timeoutMs });
}

function sha256Text(s: string | Buffer): string {
  return crypto.createHash('sha256').update(s).digest('hex');
}

function readIfFile(p: string): Buffer | null {
  try {
    const st = fs.statSync(p);
    return st.isFile() ? fs.readFileSync(p) : null;
  } catch {
    return null;
  }
}

function extractBracedBlocks(text: string, keyword: string): string[] {
  const blocks: string[] = [];
  const re = new RegExp('\\b' + keyword.replace(/[.*+?^${}()|[\]\\]/g, '\\$&') + '\\s*\\{', 'g');
  for (const m of text.matchAll(re)) {
    let depth = 1;
    const start = (m.index ?? 0) + m[0].length;
    let i = start;
    while (i < text.length && depth > 0) {
      if (text[i] === '{') depth += 1;
      else if (text[i] === '}') depth -= 1;
      i += 1;
    }
    if (depth === 0) blocks.push(text.slice(start, i - 1));
  }
  return blocks;
}

export function parseGradleModules(settingsText: string): string[] {
  const out = new Set<string>();
  const lines = settingsText.replace(/\/\/.*$/gm, '').split('\n');
  for (const line of lines) {
    const m = /(?:^|\s)include\b/.exec(line);
    if (!m) continue;
    const rest = line.slice(m.index + m[0].length);
    const trimmed = rest.trimStart();
    let seg = trimmed;
    if (trimmed.startsWith('(')) {
      const close = trimmed.indexOf(')');
      seg = close >= 0 ? trimmed.slice(1, close) : trimmed.slice(1);
    }
    const q = /['"]([^'"]+)['"]/g;
    let qm: RegExpExecArray | null;
    while ((qm = q.exec(seg)) !== null) {
      const rawMod = qm[1].trim();
      if (!rawMod) continue;
      const mod = ':' + rawMod.replace(/^:+/, '').replace(/\//g, ':');
      out.add(mod);
    }
  }
  return [...out].sort();
}

export function parseGradleFlavors(buildGradleTexts: string[]): string[] {
  const out = new Set<string>();
  for (const text of buildGradleTexts) {
    const blocks = extractBracedBlocks(text, 'productFlavors');
    for (const body of blocks) {
      const nameRe = /(?:^\s*|\}\s*)([A-Za-z_][A-Za-z0-9_]*)\s*\{/gm;
      let m: RegExpExecArray | null;
      while ((m = nameRe.exec(body)) !== null) {
        if (m[1] !== 'productFlavors') out.add(m[1]);
      }
      const createRe = /create\s*\(\s*['"]([A-Za-z0-9_]+)['"]\s*\)/g;
      while ((m = createRe.exec(body)) !== null) out.add(m[1]);
    }
  }
  return [...out].sort();
}

function parseXcodeListJson(jsonText: string, fallbackName: string, wsRel?: string, projRel?: string): XcodeDetectionInfo {
  try {
    const obj = JSON.parse(jsonText) as Record<string, Record<string, unknown>>;
    const section = obj && typeof obj === 'object' ? (obj.workspace ?? obj.project ?? null) : null;
    if (!section || typeof section !== 'object') throw new Error('no workspace/project section');
    const schemes = Array.isArray(section.schemes) ? section.schemes.filter((x): x is string => typeof x === 'string').sort() : [];
    const targets = Array.isArray(section.targets) ? section.targets.filter((x): x is string => typeof x === 'string').sort() : [];
    const configurations = Array.isArray(section.configurations) ? section.configurations.filter((x): x is string => typeof x === 'string').sort() : [];
    const name = typeof section.name === 'string' && section.name ? section.name : fallbackName;
    return { ...(wsRel ? { workspace: wsRel } : {}), ...(projRel ? { project: projRel } : {}), name, schemes, targets, configurations };
  } catch (e) {
    return {
      ...(wsRel ? { workspace: wsRel } : {}),
      ...(projRel ? { project: projRel } : {}),
      name: fallbackName,
      schemes: [],
      targets: [],
      configurations: [],
      error: e instanceof Error ? e.message : 'xcodebuild -list parse failed',
    };
  }
}

function loadDiskCache(cacheDir: string | undefined): Map<string, DetectedProject> {
  const map = new Map<string, DetectedProject>();
  if (!cacheDir) return map;
  try {
    const p = path.join(cacheDir, 'detect-cache.json');
    if (fs.existsSync(p)) {
      const raw = JSON.parse(fs.readFileSync(p, 'utf8')) as Record<string, DetectedProject>;
      for (const [k, v] of Object.entries(raw)) map.set(k, v);
    }
  } catch {
    // ignore corrupt cache file and recompute passively
  }
  return map;
}

function saveDiskCache(cacheDir: string | undefined, entries: Map<string, DetectedProject>): void {
  if (!cacheDir) return;
  try {
    fs.mkdirSync(cacheDir, { recursive: true, mode: 0o700 });
    const obj: Record<string, DetectedProject> = {};
    for (const [k, v] of entries) obj[k] = v;
    const target = path.join(cacheDir, 'detect-cache.json');
    const tmp = `${target}.${process.pid}.tmp`;
    fs.writeFileSync(tmp, JSON.stringify(obj, null, 2), { mode: 0o600 });
    fs.renameSync(tmp, target);
    try { fs.chmodSync(target, 0o600); } catch { /* best effort */ }
  } catch {
    // cache write failure must never fail passive detection
  }
}

export async function detectProject(opts: DetectProjectOptions): Promise<DetectedProject> {
  const repoRoot = path.resolve(opts.repoRoot);
  if (!fs.existsSync(repoRoot) || !fs.statSync(repoRoot).isDirectory()) {
    throw new Error(`repoRoot is not a directory: ${repoRoot}`);
  }

  const entries = fs.readdirSync(repoRoot).sort();
  const wsName = entries.find((n) => n.endsWith('.xcworkspace') && fs.statSync(path.join(repoRoot, n)).isDirectory());
  const projName = entries.find((n) => n.endsWith('.xcodeproj') && fs.statSync(path.join(repoRoot, n)).isDirectory());

  const hashParts: string[] = [];
  const addFileToFingerprint = (abs: string, label: string) => {
    const b = readIfFile(abs);
    if (b !== null) hashParts.push(label, sha256Text(b));
  };

  if (wsName) {
    addFileToFingerprint(path.join(repoRoot, wsName, 'contents.xcworkspacedata'), `${wsName}/contents.xcworkspacedata`);
    try {
      const wsText = fs.readFileSync(path.join(repoRoot, wsName, 'contents.xcworkspacedata'), 'utf8');
      const locRe = /location\s*=\s*"(?:group|container):([^"]+)"/g;
      let lm: RegExpExecArray | null;
      while ((lm = locRe.exec(wsText)) !== null) {
        const rel = lm[1];
        if (rel.endsWith('.xcodeproj')) addFileToFingerprint(path.join(repoRoot, rel, 'project.pbxproj'), `${rel}/project.pbxproj`);
      }
    } catch { /* ignore workspace data parse */ }
  }
  if (projName) addFileToFingerprint(path.join(repoRoot, projName, 'project.pbxproj'), `${projName}/project.pbxproj`);
  for (const f of ['settings.gradle', 'settings.gradle.kts', 'build.gradle', 'build.gradle.kts', 'package.json', 'Podfile']) {
    addFileToFingerprint(path.join(repoRoot, f), f);
  }

  const fingerprint = sha256Text(hashParts.join('|'));
  const cacheKey = sha256Text(`detect-v2|${repoRoot}|${fingerprint}|gradleProbe=${opts.allowGradleProbe ? '1' : '0'}`);

  const memoryMap = opts.cache ?? moduleCache;
  if (memoryMap.has(cacheKey)) {
    const hit = memoryMap.get(cacheKey)!;
    return { ...hit, cached: true };
  }
  const diskMap = loadDiskCache(opts.cacheDir);
  if (diskMap.has(cacheKey)) {
    const hit = diskMap.get(cacheKey)!;
    memoryMap.set(cacheKey, hit);
    return { ...hit, cached: true };
  }

  let xcode: XcodeDetectionInfo | null = null;
  if (wsName || projName) {
    const wsRel = wsName ?? undefined;
    const projRel = wsName ? undefined : projName;
    const fallbackName = (wsName ?? projName ?? 'App').replace(/\.(xcworkspace|xcodeproj)$/, '');
    const argv = ['xcodebuild', '-list', '-json'];
    if (wsName) argv.push('-workspace', path.join(repoRoot, wsName));
    else argv.push('-project', path.join(repoRoot, projName!));
    const r = await runVia(opts.runner, argv, repoRoot, 15_000);
    if (r.exitCode === 0 && r.stdout.trim() !== '') {
      xcode = parseXcodeListJson(r.stdout, fallbackName, wsRel, projRel);
      if (!xcode.error) {
        xcode.targets = xcode.targets.length > 0 ? xcode.targets : (projRel ? xcode.schemes : xcode.targets);
      }
    } else {
      xcode = {
        ...(wsRel ? { workspace: wsRel } : {}),
        ...(projRel ? { project: projRel } : {}),
        name: fallbackName,
        schemes: [],
        targets: [],
        configurations: [],
        error: `xcodebuild -list failed (exit ${r.exitCode})`,
      };
    }
  }

  const settingsName = entries.includes('settings.gradle.kts') ? 'settings.gradle.kts' : entries.includes('settings.gradle') ? 'settings.gradle' : undefined;
  let gradle: GradleDetectionInfo | null = null;
  if (settingsName || entries.includes('gradlew')) {
    const settingsText = settingsName ? fs.readFileSync(path.join(repoRoot, settingsName), 'utf8') : '';
    const modules = settingsName ? parseGradleModules(settingsText) : [];
    const gradleBuildFiles: string[] = [];
    const rootBuild = readIfFile(path.join(repoRoot, 'build.gradle')) ?? readIfFile(path.join(repoRoot, 'build.gradle.kts'));
    if (rootBuild) gradleBuildFiles.push(rootBuild.toString('utf8'));
    for (const mod of modules.slice(0, 32)) {
      const rel = mod.replace(/^:/, '').replace(/:/g, '/');
      const b = readIfFile(path.join(repoRoot, rel, 'build.gradle.kts')) ?? readIfFile(path.join(repoRoot, rel, 'build.gradle'));
      if (b) gradleBuildFiles.push(b.toString('utf8'));
    }
    const flavors = parseGradleFlavors(gradleBuildFiles);
    gradle = {
      ...(settingsName ? { settingsFile: settingsName } : {}),
      modules,
      flavors,
      gradleWrapper: './gradlew',
      wrapperExists: fs.existsSync(path.join(repoRoot, 'gradlew')),
    };
  }

  let packageScripts: string[] = [];
  const pkgBuf = readIfFile(path.join(repoRoot, 'package.json'));
  if (pkgBuf) {
    try {
      const pj = JSON.parse(pkgBuf.toString('utf8')) as { scripts?: Record<string, unknown> };
      if (pj.scripts && typeof pj.scripts === 'object') packageScripts = Object.keys(pj.scripts).sort();
    } catch { /* ignore malformed package.json */ }
  }

  const suggested: ProjectProfile = { version: 1 };
  if (xcode) {
    const ios: NonNullable<ProjectProfile['ios']> = { enabled: true };
    if (xcode.workspace) ios.workspace = xcode.workspace;
    else if (xcode.project) ios.project = xcode.project;
    if (xcode.schemes.length > 0) ios.scheme = xcode.schemes[0];
    if (xcode.configurations.length > 0 && xcode.configurations.includes('Debug')) ios.configuration = 'Debug';
    suggested.ios = ios;
  }
  if (gradle && gradle.modules.length > 0) {
    const android: NonNullable<ProjectProfile['android']> = {
      enabled: true,
      gradleWrapper: gradle.gradleWrapper,
      module: gradle.modules[0],
    };
    if (gradle.flavors.length > 0) android.flavor = gradle.flavors[0];
    suggested.android = android;
  }
  if (Object.keys(suggested).length <= 1) suggested.safety = { allowDeviceErase: 'wb_owned_only' };

  const parsedSuggested = ProjectProfileSchema.parse(suggested);
  const result: DetectedProject = {
    repoRoot,
    fingerprint,
    cached: false,
    xcode,
    gradle,
    packageScripts,
    suggestedProfile: parsedSuggested,
  };

  memoryMap.set(cacheKey, result);
  diskMap.set(cacheKey, result);
  saveDiskCache(opts.cacheDir, diskMap);
  return result;
}

export function clearDetectCacheForTests(): void {
  moduleCache.clear();
}
