import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { afterEach, describe, expect, it } from 'vitest';
import {
  discoverWorkspaceTopology,
  scanGitRepos,
  readRepoManifestProjects,
} from '@wb/workspace/multi/repo-inventory';
import {
  loadOrInitProjectConfig,
  renderProjectConfigYaml,
  type ProjectConfigSpec,
} from '@wb/workspace/multi/project-config';

const tmpRoots: string[] = [];
function makeTmp(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-wsm02-test-'));
  tmpRoots.push(d);
  return d;
}

afterEach(() => {
  while (tmpRoots.length) {
    try { fs.rmSync(tmpRoots.pop()!, { recursive: true, force: true }); } catch {}
  }
});

function gitInit(dir: string): void {
  fs.mkdirSync(dir, { recursive: true });
  execFileSync('git', ['init', '-q', '-b', 'main'], { cwd: dir });
}

function snapshotTree(root: string): Record<string, { mtimeMs: number; sha?: string }> {
  const out: Record<string, { mtimeMs: number; sha?: string }> = {};
  const walk = (dir: string) => {
    const st = fs.lstatSync(dir);
    out[path.relative(root, dir) || '.'] = { mtimeMs: st.mtimeMs };
    if (!st.isDirectory() || st.isSymbolicLink()) return;
    for (const name of fs.readdirSync(dir).sort()) {
      const full = path.join(dir, name);
      const cst = fs.lstatSync(full);
      const rel = path.relative(root, full);
      if (cst.isSymbolicLink()) {
        out[rel] = { mtimeMs: cst.mtimeMs, sha: 'symlink:' + fs.readlinkSync(full) };
      } else if (cst.isDirectory()) {
        walk(full);
      } else {
        out[rel] = { mtimeMs: cst.mtimeMs, sha: crypto.createHash('sha256').update(fs.readFileSync(full)).digest('hex') };
      }
    }
  };
  walk(root);
  return out;
}

describe('repo-inventory topology & git repo scan (read-only, bounded, symlink-safe)', () => {
  it('classifies 5 topology fixture types correctly (single-git, flat multi-git, nested multi-git, submodules, repo-manifest, plain)', async () => {
    const root = makeTmp();

    const single = path.join(root, 'single');
    gitInit(single);
    expect(await discoverWorkspaceTopology(single)).toBe('single-git');

    const flat = path.join(root, 'flat');
    fs.mkdirSync(flat);
    for (const r of ['app-ios', 'shared-kmp', 'backend']) gitInit(path.join(flat, r));
    expect(await discoverWorkspaceTopology(flat)).toBe('multi-git');
    const flatRepos = await scanGitRepos(flat);
    expect(flatRepos).toHaveLength(3);
    expect(new Set(flatRepos.map((r) => r.id)).size).toBe(3);
    expect(flatRepos.map((r) => r.relPath).sort()).toEqual(['app-ios', 'backend', 'shared-kmp']);
    for (const r of flatRepos) {
      expect(r.relPath).not.toContain('\\');
      expect(r.relPath.startsWith('/')).toBe(false);
      expect(r.relPath.startsWith('..')).toBe(false);
    }

    const nested = path.join(root, 'nested');
    gitInit(nested);
    gitInit(path.join(nested, 'modules', 'subA'));
    gitInit(path.join(nested, 'subB'));
    // Fake .git planted inside node_modules must be ignored
    fs.mkdirSync(path.join(nested, 'node_modules', 'fakepkg', '.git'), { recursive: true });
    const nestedTopo = await discoverWorkspaceTopology(nested);
    expect(nestedTopo).toBe('multi-git');
    const nestedRepos = await scanGitRepos(nested);
    const rels = nestedRepos.map((r) => r.relPath);
    expect(rels).toContain('modules/subA');
    expect(rels).toContain('subB');
    expect(rels.some((r) => r.includes('node_modules') || r.includes('.git'))).toBe(false);

    // Depth limit: deeply nested repo at depth 5 excluded by default maxDepth 4, found with maxDepth 6
    gitInit(path.join(nested, 'a', 'b', 'c', 'd', 'deep'));
    const defaultScan = await scanGitRepos(nested);
    expect(defaultScan.some((r) => r.relPath.includes('deep'))).toBe(false);
    const deepScan = await scanGitRepos(nested, { maxDepth: 7 });
    expect(deepScan.some((r) => r.relPath === 'a/b/c/d/deep')).toBe(true);

    const submods = path.join(root, 'submods');
    gitInit(submods);
    fs.writeFileSync(path.join(submods, '.gitmodules'), '[submodule "s1"]\n\tpath = vendor-lib\n\turl = ./vendor-lib\n');
    expect(await discoverWorkspaceTopology(submods)).toBe('submodules');

    const repoM = path.join(root, 'repo-m');
    fs.mkdirSync(path.join(repoM, '.repo'), { recursive: true });
    fs.writeFileSync(path.join(repoM, '.repo', 'manifest.xml'), '<manifest><project name="p/x" path="x"/></manifest>');
    expect(await discoverWorkspaceTopology(repoM)).toBe('repo-manifest');

    const plainDir = path.join(root, 'plain');
    fs.mkdirSync(path.join(plainDir, 'docs'), { recursive: true });
    expect(await discoverWorkspaceTopology(plainDir)).toBe('plain');
  });

  it('never follows symlink pointing outside rootDir', async () => {
    const root = makeTmp();
    const external = path.join(root, 'external-repo');
    gitInit(external);
    const scanned = path.join(root, 'scanned-root');
    fs.mkdirSync(scanned, { recursive: true });
    fs.symlinkSync(external, path.join(scanned, 'escape-link'));

    const repos = await scanGitRepos(scanned);
    expect(repos).toHaveLength(0);
    expect(await discoverWorkspaceTopology(scanned)).toBe('plain');
  });

  it('readRepoManifestProjects parses <project> path default, XML entities and never stores remote URLs with credentials', () => {
    const root = makeTmp();
    const manifestDir = path.join(root, '.repo');
    fs.mkdirSync(manifestDir, { recursive: true });
    const xmlPath = path.join(manifestDir, 'manifest.xml');
    fs.writeFileSync(xmlPath, `<?xml version="1.0" encoding="UTF-8"?>
<manifest>
  <remote name="origin" fetch="https://user:secret-token@g.example.internal/"/>
  <default remote="origin" revision="refs/heads/release-1"/>
  <project name="platform/frameworks/&amp;base" path="frameworks/base" revision="main"/>
  <project name='external/&#x74;ool' />
  <project name="evil/path" path="../outside"/>
</manifest>
`);
    // First test clean manifest without evil path
    const cleanXml = fs.readFileSync(xmlPath, 'utf8').replace(/\s*<project name="evil\/path"[^\n]+\n/, '\n');
    fs.writeFileSync(xmlPath, cleanXml);
    const projects = readRepoManifestProjects(xmlPath);
    expect(projects).toHaveLength(2);
    expect(projects[0]!.relPath).toBe('frameworks/base');
    expect(projects[0]!.gitlabProjectPath).toContain('platform/frameworks/&base');
    expect(projects[1]!.relPath).toBe('external/tool'); // default path = name, hex entity &#x74; decoded
    const serialized = JSON.stringify(projects);
    expect(serialized).not.toContain('https://');
    expect(serialized).not.toContain('secret-token');

    // Malicious path=".." is rejected rather than escaping rootDir
    fs.writeFileSync(xmlPath, cleanXml + '<manifest><project name="bad" path="../evil"/></manifest>\n');
    expect(() => readRepoManifestProjects(xmlPath)).toThrowError(/relPath/);
  });

  it('probes do not modify any file contents or mtime in fixture directories', async () => {
    const root = makeTmp();
    gitInit(path.join(root, 'A'));
    gitInit(path.join(root, 'B'));
    fs.writeFileSync(path.join(root, '.workbench.yml'), [
      'projectKey: readonly-proj',
      'workspaceRoot: ' + JSON.stringify(root),
      'topology: "multi-git"',
      'repos:',
      '  - id: "A"',
      '    relPath: "A"',
      '    originalRoot: ' + JSON.stringify(path.join(root, 'A')),
      '  - id: "B"',
      '    relPath: "B"',
      '    originalRoot: ' + JSON.stringify(path.join(root, 'B')),
      '',
    ].join('\n'));
    const root2 = path.join(root, 'plain-sub');
    fs.mkdirSync(root2);

    const before = snapshotTree(root);
    await discoverWorkspaceTopology(root);
    await scanGitRepos(root);
    await loadOrInitProjectConfig(root);
    await loadOrInitProjectConfig(root2); // detected init must NOT write .workbench.yml

    expect(fs.existsSync(path.join(root2, '.workbench.yml'))).toBe(false);
    expect(snapshotTree(root)).toEqual(before);
  });
});

describe('.workbench.yml parsing, round-trip, profile passthrough and guards', () => {
  it('renders and reloads identically (round-trip) including repos, pool, bootstrap and profile passthrough', async () => {
    const root = makeTmp();
    const repoA = path.join(root, 'ios-app');
    const repoB = path.join(root, 'shared-kmp');
    gitInit(repoA);
    gitInit(repoB);

    const config: ProjectConfigSpec = {
      projectKey: 'demo-multi',
      workspaceRoot: root,
      topology: 'multi-git',
      isolationPolicy: 'worktree',
      includeBaselineChanges: true,
      repos: [
        { id: 'ios', relPath: 'ios-app', originalRoot: repoA, defaultBranch: 'main' },
        { id: 'shared', relPath: 'shared-kmp', originalRoot: repoB, defaultBranch: 'main' },
      ],
      pool: { poolIds: ['pool-a'], ownership: 'dedicated', maxWaitMs: 1500, tags: ['mac'] },
      bootstrap: {
        kind: 'script',
        argv: ['/bin/bash', './bootstrap.sh'],
        cwdRelPath: 'scripts',
        timeoutMs: 120_000,
        remoteWrites: 'local-only',
      },
      profile: {
        ios: { scheme: 'DemoApp', workspace: 'DemoApp.xcworkspace', flags: ['-quiet'] },
        nestedFlow: { enabled: true, retries: 3 },
      },
    };

    const yamlText = renderProjectConfigYaml(config);
    fs.writeFileSync(path.join(root, '.workbench.yml'), yamlText);
    const loaded = await loadOrInitProjectConfig(root);
    expect(loaded.source).toBe('file');
    expect(loaded.spec).toEqual(config);

    // Second generation render also round-trips
    const yaml2 = renderProjectConfigYaml(loaded.spec);
    const otherRoot = makeTmp();
    fs.writeFileSync(path.join(otherRoot, '.workbench.yml'), yaml2);
    const loaded2 = await loadOrInitProjectConfig(otherRoot, path.join(otherRoot, '.workbench.yml'));
    expect(loaded2.spec).toEqual(loaded.spec);
  });

  it('parses hand-written block & flow YAML, keeps profile without deep M3 validation, and rejects bad fields', async () => {
    const root = makeTmp();
    gitInit(path.join(root, 'r1'));
    const cfgPath = path.join(root, '.workbench.yml');
    fs.writeFileSync(cfgPath, [
      'projectKey: hand-written',
      `workspaceRoot: ${root}`,
      'topology: multi-git',
      'isolationPolicy: ftc-worktree',
      'repos:',
      '  - id: r1',
      '    relPath: r1',
      `    originalRoot: ${path.join(root, 'r1')}`,
      '    defaultBranch: main',
      'pool:',
      '  tags: [p1, p2]',
      '  ownership: borrowed',
      'bootstrap:',
      '  kind: ftc',
      '  entryBranch: trunk',
      'profile: { ios: { scheme: Demo }, note: "hello: world # not comment" }',
      '',
    ].join('\n'));
    const loaded = await loadOrInitProjectConfig(root);
    expect(loaded.spec.isolationPolicy).toBe('ftc-worktree');
    expect(loaded.spec.pool?.ownership).toBe('borrowed');
    expect(loaded.spec.bootstrap?.kind).toBe('ftc');
    expect(loaded.spec.profile).toEqual({ ios: { scheme: 'Demo' }, note: 'hello: world # not comment' });
    expect(renderProjectConfigYaml(loaded.spec)).toBeTruthy();

    // Unknown top-level key
    fs.writeFileSync(cfgPath, fs.readFileSync(cfgPath, 'utf8') + 'unknownOption: 1\n');
    await expect(loadOrInitProjectConfig(root)).rejects.toMatchObject({ code: 'INVALID_INPUT', reasonCode: 'unknown_config_key' });

    // relPath: '..' rejected
    fs.writeFileSync(cfgPath, [
      'projectKey: bad-rel',
      'topology: multi-git',
      'repos:',
      '  - id: bad',
      '    relPath: ".."',
      '    originalRoot: /tmp/bad',
      '',
    ].join('\n'));
    await expect(loadOrInitProjectConfig(root)).rejects.toMatchObject({ code: 'INVALID_INPUT' });

    // bootstrap script cwdRelPath ../x rejected
    fs.writeFileSync(cfgPath, [
      'projectKey: bad-boot',
      'topology: plain',
      'repos:',
      '  - id: r1',
      '    relPath: r1',
      '    originalRoot: /tmp/r1',
      'bootstrap:',
      '  kind: script',
      '  argv: ["/bin/echo", "hi"]',
      '  cwdRelPath: "../x"',
      '',
    ].join('\n'));
    await expect(loadOrInitProjectConfig(root)).rejects.toMatchObject({ code: 'INVALID_INPUT' });

    // profile non-mapping rejected
    fs.writeFileSync(cfgPath, [
      'projectKey: bad-prof',
      'topology: plain',
      'repos:',
      '  - id: r1',
      '    relPath: r1',
      '    originalRoot: /tmp/r1',
      'profile: [not, a, mapping]',
      '',
    ].join('\n'));
    await expect(loadOrInitProjectConfig(root)).rejects.toMatchObject({ code: 'INVALID_INPUT', reasonCode: 'profile_not_mapping' });
  });

  it('legacy workbench.yaml / workbench.project.yaml refused with migration hint unless explicitPath given; detected mode writes nothing', async () => {
    const root = makeTmp();
    gitInit(path.join(root, 'sub'));
    const cfgContent = renderProjectConfigYaml({
      projectKey: 'legacy-test',
      workspaceRoot: root,
      topology: 'multi-git',
      isolationPolicy: 'auto',
      includeBaselineChanges: true,
      repos: [{ id: 'sub', relPath: 'sub', originalRoot: path.join(root, 'sub'), defaultBranch: 'main' }],
    });

    fs.writeFileSync(path.join(root, 'workbench.yaml'), cfgContent);
    await expect(loadOrInitProjectConfig(root)).rejects.toMatchObject({ code: 'INVALID_INPUT', reasonCode: 'legacy_config_filename' });
    await expect(loadOrInitProjectConfig(root)).rejects.toThrowError(/\.workbench\.yml/);

    // Even if primary exists alongside legacy, never mix-read: throws migration error without explicitPath
    fs.writeFileSync(path.join(root, '.workbench.yml'), cfgContent);
    await expect(loadOrInitProjectConfig(root)).rejects.toMatchObject({ code: 'INVALID_INPUT', reasonCode: 'legacy_config_filename' });

    // Explicit path bypasses legacy filename guard
    const viaExplicit = await loadOrInitProjectConfig(root, path.join(root, 'workbench.yaml'));
    expect(viaExplicit.source).toBe('file');
    expect(viaExplicit.spec.projectKey).toBe('legacy-test');

    // workbench.project.yaml also guarded
    fs.rmSync(path.join(root, 'workbench.yaml'));
    fs.writeFileSync(path.join(root, 'workbench.project.yaml'), cfgContent);
    await expect(loadOrInitProjectConfig(root)).rejects.toMatchObject({ code: 'INVALID_INPUT', reasonCode: 'legacy_config_filename' });
  });
});
