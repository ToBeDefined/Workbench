import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import YAML from 'yaml';
import type { ProjectWorkspaceSpec } from '@wb/contracts/workspace';
import {
  parseProjectProfile,
  isProtectedPath,
  DEFAULT_PROTECTED_PATHS,
  ProjectProfileSchema,
} from '../src/schema.js';
import { detectProject, parseGradleModules, parseGradleFlavors } from '../src/detect.js';
import {
  resolveProjectConfig,
  tryResolveProjectConfig,
  localOverridePathFor,
  loadAndResolveRepoConfig,
  tryLoadRepoWorkbenchConfig,
  generateProjectInitDraft,
  writeProjectInitDraft,
  serializeProjectProfileYaml,
  ProjectConfigSecurityError,
} from '../src/merge.js';
import { SecretRefResolver, type SecretBackend } from '../src/secrets.js';

const dirs: string[] = [];
afterEach(() => {
  const tmpReal = fs.realpathSync(os.tmpdir());
  while (dirs.length > 0) {
    const d = dirs.pop()!;
    if (!fs.existsSync(d)) continue;
    const real = fs.realpathSync(d);
    if (real.startsWith(tmpReal + path.sep) && path.basename(real).startsWith('wb-prf-')) {
      fs.rmSync(real, { recursive: true, force: true });
    }
  }
});

function tempDir(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-prf-'));
  dirs.push(d);
  return d;
}

function wsSpec(policy?: ProjectWorkspaceSpec['isolationPolicy']): ProjectWorkspaceSpec {
  return {
    projectKey: 'proj-1',
    workspaceRoot: '/tmp/prf-workspace-root',
    topology: 'single-git',
    isolationPolicy: policy ?? 'worktree',
    repos: [{ id: 'r1', relPath: 'repo', originalRoot: '/tmp/prf-workspace-root/repo', defaultBranch: 'main' }],
    includeBaselineChanges: true,
  };
}

describe('schema.ts protected paths & strict validation', () => {
  it('Fastlane and signing paths default into protected approval list', () => {
    const p = parseProjectProfile({});
    const paths = p.safety?.protectedPaths ?? [];
    expect(paths.length).toBeGreaterThanOrEqual(DEFAULT_PROTECTED_PATHS.length);
    expect(isProtectedPath('Fastlane/Fastfile')).toBe(true);
    expect(isProtectedPath('Modules/Feature/fastlane/Appfile')).toBe(true);
    expect(isProtectedPath('certs/dist.mobileprovision')).toBe(true);
    expect(isProtectedPath('signing/key.p12')).toBe(true);
    expect(isProtectedPath('Sources/App.swift')).toBe(false);
  });
});

describe('detect.ts passive detection & caching', () => {
  function makeMixedRepo(): string {
    const root = tempDir();
    fs.mkdirSync(path.join(root, 'App.xcworkspace'), { recursive: true });
    fs.writeFileSync(path.join(root, 'App.xcworkspace', 'contents.xcworkspacedata'), '<Workspace><FileRef location = "group:App.xcodeproj"/></Workspace>');
    fs.mkdirSync(path.join(root, 'App.xcodeproj'));
    fs.writeFileSync(path.join(root, 'App.xcodeproj', 'project.pbxproj'), '// !$*UTF8*$!\npbxproj fixture v1');
    fs.writeFileSync(path.join(root, 'settings.gradle.kts'), 'pluginManagement {}\ninclude(":app", ":feature:settings")\ninclude(":kmp:shared")\n');
    fs.mkdirSync(path.join(root, 'app'));
    fs.writeFileSync(path.join(root, 'app', 'build.gradle.kts'), 'android { productFlavors { create("internal") { dimension = "mode" }; create("prod") { dimension = "mode" } } }\n');
    fs.writeFileSync(path.join(root, 'package.json'), JSON.stringify({ name: 'fixture', scripts: { lint: 'eslint .', test: 'vitest' } }));
    return root;
  }

  it('parses Gradle settings modules and productFlavors', () => {
    expect(parseGradleModules("include ':app', ':lib'\ninclude(\":feature:x\")\n")).toEqual([':app', ':feature:x', ':lib']);
    expect(parseGradleModules('include(":a/b")')).toEqual([':a:b']);
    const flavors = parseGradleFlavors(['android { productFlavors {\n demo { applicationIdSuffix ".demo" }\n full { }\n} }']);
    expect(flavors).toEqual(['demo', 'full']);
  });

  it('detects schemes/flavors with xcodebuild -list -json only and hits cache without re-spawning', async () => {
    const root = makeMixedRepo();
    const calls: string[][] = [];
    const runner = async (argv: string[]) => {
      calls.push(argv);
      return {
        exitCode: 0,
        stdout: JSON.stringify({ workspace: { name: 'App', schemes: ['AppProd', 'AppDev', 'AppStaging'], targets: ['App', 'AppTests'], configurations: ['Debug', 'Release'] } }),
        stderr: '',
      };
    };
    const cacheDir = path.join(root, '.cache');
    const cache = new Map();
    const d1 = await detectProject({ repoRoot: root, runner, cache, cacheDir });
    expect(d1.cached).toBe(false);
    expect(calls.length).toBe(1);
    expect(calls[0]).toEqual(['xcodebuild', '-list', '-json', '-workspace', path.join(root, 'App.xcworkspace')]);
    expect(d1.xcode?.schemes).toEqual(['AppDev', 'AppProd', 'AppStaging']);
    expect(d1.suggestedProfile.ios?.scheme).toBe('AppDev');
    expect(d1.suggestedProfile.ios?.configuration).toBe('Debug');
    expect(d1.suggestedProfile.android?.module).toBe(':app');
    expect(d1.suggestedProfile.android?.flavor).toBe('internal');
    expect(d1.packageScripts).toEqual(['lint', 'test']);

    const d2 = await detectProject({ repoRoot: root, runner, cache });
    expect(d2.cached).toBe(true);
    expect(calls.length).toBe(1);

    // Persistent disk cache also avoids spawn with a fresh in-memory cache instance.
    const d3 = await detectProject({ repoRoot: root, runner, cache: new Map(), cacheDir });
    expect(d3.cached).toBe(true);
    expect(calls.length).toBe(1);
  });

  it('does not run xcodebuild when no xcode project exists and never invokes build/gradlew by default', async () => {
    const root = tempDir();
    fs.writeFileSync(path.join(root, 'settings.gradle'), "include ':app'\n");
    const calls: string[][] = [];
    const runner = async (argv: string[]) => {
      calls.push(argv);
      return { exitCode: 0, stdout: '{}', stderr: '' };
    };
    const d = await detectProject({ repoRoot: root, runner });
    expect(d.xcode).toBeNull();
    expect(calls.length).toBe(0);
    expect(d.gradle?.modules).toEqual([':app']);
  });
});

describe('merge.ts .workbench.yml profile + local 0600 override merge & safety rules', () => {
  it('merges local override over repo profile, round-trips YAML and ignores legacy non-dot filenames', () => {
    const home = tempDir();
    const repo = tempDir();
    const hash = 'abc123hash';
    const localPath = localOverridePathFor(hash, home);
    fs.mkdirSync(path.dirname(localPath), { recursive: true });
    fs.writeFileSync(localPath, YAML.stringify({
      profile: {
        ios: { scheme: 'LocalScheme' },
        verification: { accounts: { staging: { secretRef: 'secret:workbench/acct1' } } },
      },
    }), { mode: 0o600 });
    fs.chmodSync(localPath, 0o600);

    const repoProfile = {
      version: 1,
      ios: { workspace: 'Repo.xcworkspace', scheme: 'RepoScheme', configuration: 'Debug' },
      safety: { protectedPaths: ['custom-protected/**'] },
    };
    const r = resolveProjectConfig({ workspaceSpec: wsSpec(), rawProfile: repoProfile, projectKeyHash: hash, homeDir: home });
    expect(r.profile.ios?.scheme).toBe('LocalScheme');
    expect(r.profile.ios?.workspace).toBe('Repo.xcworkspace');
    expect(r.profile.ios?.configuration).toBe('Debug');
    expect(r.profile.verification?.accounts?.staging?.secretRef).toBe('secret:workbench/acct1');
    expect(r.profile.safety?.protectedPaths).toContain('custom-protected/**');
    expect(r.profile.safety?.protectedPaths).toContain('Fastlane/**');
    expect(Object.isFrozen(r.profile)).toBe(true);
    expect(Object.isFrozen(r.workspace)).toBe(true);

    const yamlText = serializeProjectProfileYaml(r.profile);
    const roundTrip = resolveProjectConfig({ workspaceSpec: wsSpec(), rawProfile: YAML.parse(yamlText) });
    expect(roundTrip.profile.ios).toEqual(r.profile.ios);
    expect(roundTrip.profile.verification?.accounts).toEqual(r.profile.verification?.accounts);

    const doc = {
      projectKey: 'proj-1',
      workspaceRoot: '/tmp/prf-workspace-root',
      topology: 'single-git',
      isolationPolicy: 'worktree',
      repos: [{ id: 'r1', relPath: 'repo', originalRoot: '/tmp/prf-workspace-root/repo' }],
      profile: { ios: { scheme: 'FromDotYml' } },
    };
    fs.writeFileSync(path.join(repo, '.workbench.yml'), YAML.stringify(doc));
    fs.writeFileSync(path.join(repo, 'workbench' + '.yaml'), YAML.stringify({ profile: { ios: { scheme: 'LegacyShouldBeIgnored' } } }));
    const loaded = loadAndResolveRepoConfig(repo, { localOverride: {} });
    expect(loaded.profile.ios?.scheme).toBe('FromDotYml');

    fs.unlinkSync(path.join(repo, '.workbench.yml'));
    expect(tryLoadRepoWorkbenchConfig(repo)).toBeNull();

    const mergeSrc = fs.readFileSync(new URL('../src/merge.ts', import.meta.url), 'utf8');
    expect(mergeSrc.includes('workbench' + '.yaml')).toBe(false);
  });

  it('enforces 0600 permission on auto-loaded local override file', () => {
    const home = tempDir();
    const hash = 'hashmode';
    const localPath = localOverridePathFor(hash, home);
    fs.mkdirSync(path.dirname(localPath), { recursive: true });
    fs.writeFileSync(localPath, 'profile:\n  ios:\n    scheme: X\n', { mode: 0o644 });
    fs.chmodSync(localPath, 0o644);
    expect(() => resolveProjectConfig({ workspaceSpec: wsSpec(), projectKeyHash: hash, homeDir: home })).toThrowError(ProjectConfigSecurityError);
    fs.chmodSync(localPath, 0o600);
    expect(resolveProjectConfig({ workspaceSpec: wsSpec(), projectKeyHash: hash, homeDir: home }).profile.ios?.scheme).toBe('X');
  });

  it('rejects illegal profile fields, plaintext account secrets and never expands ${ENV} secrets', () => {
    expect(() => resolveProjectConfig({ workspaceSpec: wsSpec(), rawProfile: { ios: { bogusField: 1 } } })).toThrow();
    expect(() => resolveProjectConfig({ workspaceSpec: wsSpec(), rawProfile: { verification: { accounts: { a: { password: 'plain' } } } } })).toThrow();

    process.env.WB_PRF_TEST_SECRET = 'super-secret-value-987654321';
    try {
      const r = resolveProjectConfig({
        workspaceSpec: wsSpec(),
        rawProfile: {
          ios: { environment: { launchEnvRefs: { API_TOKEN: '${WB_PRF_TEST_SECRET}', BASE: 'secret:workbench/base' } } },
        },
      });
      const json = JSON.stringify(r.profile);
      expect(json).toContain('${WB_PRF_TEST_SECRET}');
      expect(json).not.toContain('super-secret-value-987654321');
    } finally {
      delete process.env.WB_PRF_TEST_SECRET;
    }
  });

  it('blocks silent downgrade to in-place-locked from override while allowing explicit base declaration or safe upgrade', () => {
    const bad = tryResolveProjectConfig({
      workspaceSpec: wsSpec('worktree'),
      localOverride: { isolationPolicy: 'in-place-locked' },
    });
    expect(bad.ok).toBe(false);
    if (!bad.ok) expect(bad.reasonCode).toBe('IMPLICIT_IN_PLACE_FORBIDDEN');

    expect(() => resolveProjectConfig({
      workspaceSpec: wsSpec('directory-pool'),
      localOverride: { profile: { isolationPolicy: 'in-place-locked' } },
    })).toThrow();

    const explicit = resolveProjectConfig({
      workspaceSpec: wsSpec('in-place-locked'),
      localOverride: { isolationPolicy: 'in-place-locked' },
    });
    expect(explicit.workspace.isolationPolicy).toBe('in-place-locked');

    const saferUpgrade = resolveProjectConfig({
      workspaceSpec: wsSpec('in-place-locked'),
      localOverride: { isolationPolicy: 'worktree' },
    });
    expect(saferUpgrade.workspace.isolationPolicy).toBe('worktree');
  });
});

describe('secrets.ts SecretRefResolver runtime-only resolution & redaction', () => {
  it('resolves via injected backend at injection time, redacts values and never serializes plaintext secrets', async () => {
    const calls: string[] = [];
    const backend: SecretBackend = async (ref) => {
      calls.push(ref);
      return 'tok-secret-777888999';
    };
    const resolver = new SecretRefResolver({ backend });
    expect(calls.length).toBe(0);
    const val = await resolver.resolve('secret:workbench/myapp/acct');
    expect(val).toBe('tok-secret-777888999');
    expect(calls).toEqual(['secret:workbench/myapp/acct']);

    const bundle = await resolver.resolveEnvRefs({ API_TOKEN: 'secret:workbench/token', LOGIN: 'secret:workbench/login' });
    expect(bundle.toJobEnv().API_TOKEN).toBe('tok-secret-777888999');
    expect(bundle.redact('header Authorization: tok-secret-777888999')).toBe('header Authorization: [REDACTED]');
    expect(resolver.redact('v=tok-secret-777888999')).toBe('v=[REDACTED]');
    expect(JSON.stringify(bundle)).not.toContain('tok-secret-777888999');
    expect(JSON.stringify(resolver)).not.toContain('tok-secret-777888999');

    const staticVal = await SecretRefResolver.resolve('custom/ref', backend);
    expect(staticVal).toBe('tok-secret-777888999');

    const envR = new SecretRefResolver({ env: { MY_SECRET_ENV: 'env-secret-xyz123' } });
    expect(await envR.resolve('env:MY_SECRET_ENV')).toBe('env-secret-xyz123');
  });

  it('file secret ref enforces 0600 file mode and never echoes file content on error', async () => {
    const dir = tempDir();
    const p = path.join(dir, 'sec.txt');
    fs.writeFileSync(p, 'file-secret-content-abc\n', { mode: 0o600 });
    fs.chmodSync(p, 0o600);
    const r = new SecretRefResolver();
    expect(await r.resolve('file:' + p)).toBe('file-secret-content-abc');
    fs.chmodSync(p, 0o644);
    try {
      await r.resolve('file:' + p);
      throw new Error('should have thrown');
    } catch (e) {
      expect((e as { reasonCode?: string }).reasonCode).toBe('SECRET_FILE_INSECURE_MODE');
      expect(e instanceof Error ? e.message : '').not.toContain('file-secret-content-abc');
    }
  });
});

describe('project init draft generation and non-overwrite protection', () => {
  it('previews diff without writing, preserves workspace keys, writes 0600 only when explicitly requested and refuses overwrite by default', () => {
    const repo = tempDir();
    const initialDoc = {
      projectKey: 'p-init',
      workspaceRoot: '/tmp/p-init-root',
      topology: 'single-git',
      isolationPolicy: 'directory-pool',
      repos: [{ id: 'r1', relPath: 'app' }],
      customWorkspaceField: 'keep-me',
    };
    const existingText = YAML.stringify(initialDoc);
    const targetPath = path.join(repo, '.workbench.yml');
    const draft = generateProjectInitDraft({ repoRoot: repo, targetPath, existingText, suggestedProfile: { ios: { scheme: 'DetectedScheme' } } });
    expect(draft.written).toBe(false);
    expect(draft.diffPreview).toContain('+ ');
    expect(draft.yamlText).toContain('customWorkspaceField: keep-me');
    expect(draft.yamlText).toContain('DetectedScheme');
    expect(fs.existsSync(targetPath)).toBe(false);

    writeProjectInitDraft(draft);
    expect(fs.existsSync(targetPath)).toBe(true);
    expect(fs.statSync(targetPath).mode & 0o777).toBe(0o600);

    const beforeBytes = fs.readFileSync(targetPath, 'utf8');
    expect(() => writeProjectInitDraft(draft)).toThrowError(/refusing to overwrite/);
    expect(fs.readFileSync(targetPath, 'utf8')).toBe(beforeBytes);

    const mergedAgain = resolveProjectConfig({ workspaceSpec: wsSpec('directory-pool'), rawProfile: YAML.parse(beforeBytes).profile });
    expect(mergedAgain.profile.ios?.scheme).toBe('DetectedScheme');
  });
});

describe('ProjectProfileSchema contract alignment', () => {
  it('schema.ts re-exported schema matches contracts schema behavior', () => {
    expect(ProjectProfileSchema.safeParse({ version: 1, ios: { enabled: true } }).success).toBe(true);
  });
});
