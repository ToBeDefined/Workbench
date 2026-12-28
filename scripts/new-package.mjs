#!/usr/bin/env node
/**
 * Idempotent package scaffolder.
 *
 * Usage:
 *   node scripts/new-package.mjs packages/foo --name @wb/foo [--deps @wb/contracts@workspace:* zod@^4.6.7]
 *   node scripts/new-package.mjs --self-test
 */
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { ROOT_DIR, VALID_PKG_DIR_RE, buildPackageIndex, expectedExportsForDir } from './lib/package-map.mjs';

export function parseDepsArg(tokens) {
  const deps = {};
  for (const raw of tokens) {
    if (!raw || raw.startsWith('--')) continue;
    const at = raw.lastIndexOf('@');
    if (at > 0) {
      const name = raw.slice(0, at);
      const ver = raw.slice(at + 1);
      deps[name] = ver;
    } else if (raw.startsWith('@wb/')) {
      deps[raw] = 'workspace:*';
    } else {
      deps[raw] = '*';
    }
  }
  return deps;
}

export function createPackage({ rootDir = ROOT_DIR, dir, name, deps = {} }) {
  if (!VALID_PKG_DIR_RE.test(dir || '') || dir.split('/').includes('..')) {
    throw new Error(`Invalid package dir '${dir}': expected packages/<name>, apps/<name> or clients/<name>`);
  }
  const { byDir } = buildPackageIndex(rootDir);
  const layerInfo = byDir.get(dir);
  const npmName = name || layerInfo?.npmName;
  if (!npmName || typeof npmName !== 'string' || !npmName.startsWith('@')) {
    throw new Error(`Package npm name required (--name @wb/...); none found in package-layers.json for ${dir}`);
  }

  const absDir = path.join(rootDir, dir);
  const pkgJsonPath = path.join(absDir, 'package.json');
  const tsconfigPath = path.join(absDir, 'tsconfig.json');

  if (fs.existsSync(pkgJsonPath)) {
    return { created: false, pkgJsonPath, tsconfigPath };
  }

  fs.mkdirSync(path.join(absDir, 'src'), { recursive: true });

  const rootPkgJson = fs.existsSync(path.join(rootDir, 'package.json'))
    ? JSON.parse(fs.readFileSync(path.join(rootDir, 'package.json'), 'utf8'))
    : {};
  const zodVersion = rootPkgJson.devDependencies?.zod || '^4.6.7';
  const dependencies = { zod: zodVersion, ...deps };
  const sortedDeps = {};
  for (const k of Object.keys(dependencies).sort()) sortedDeps[k] = dependencies[k];

  const pkgJson = {
    name: npmName,
    version: '0.0.0',
    private: true,
    type: 'module',
    scripts: {
      build: 'tsc -p tsconfig.json',
      typecheck: 'tsc -p tsconfig.json --noEmit',
      test: 'vitest run --passWithNoTests',
    },
    exports: expectedExportsForDir(rootDir, dir) || {},
    dependencies: sortedDeps,
  };

  const tmp = `${pkgJsonPath}.${process.pid}.tmp`;
  fs.writeFileSync(tmp, `${JSON.stringify(pkgJson, null, 2)}\n`, 'utf8');
  fs.renameSync(tmp, pkgJsonPath);

  let createdTsconfig = false;
  if (!fs.existsSync(tsconfigPath)) {
    const tsconfig = {
      extends: '../../tsconfig.base.json',
      compilerOptions: {
        rootDir: './src',
        outDir: './dist',
      },
      include: ['src/**/*.ts', 'src/**/*.tsx'],
      exclude: ['node_modules', 'dist'],
    };
    fs.writeFileSync(tsconfigPath, `${JSON.stringify(tsconfig, null, 2)}\n`, 'utf8');
    createdTsconfig = true;
  }

  return { created: true, createdTsconfig, pkgJsonPath, tsconfigPath, packageJson: pkgJson };
}

function runSelfTest() {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-new-package-selftest-'));
  try {
    fs.mkdirSync(path.join(tmp, 'plan'), { recursive: true });
    fs.mkdirSync(path.join(tmp, 'plan/tasks'), { recursive: true });
    for (const f of ['package-exports-contract.json', 'package-layers.json']) {
      fs.copyFileSync(path.join(ROOT_DIR, 'plan', f), path.join(tmp, 'plan', f));
    }
    for (const f of fs.readdirSync(path.join(ROOT_DIR, 'plan/tasks')).filter((x) => x.endsWith('.json'))) {
      fs.copyFileSync(path.join(ROOT_DIR, 'plan/tasks', f), path.join(tmp, 'plan/tasks', f));
    }
    fs.writeFileSync(path.join(tmp, 'package.json'), `${JSON.stringify({ devDependencies: { zod: '^4.6.7' } })}\n`);

    const r1 = createPackage({
      rootDir: tmp,
      dir: 'packages/contracts',
      name: '@wb/contracts',
      deps: parseDepsArg(['@wb/contracts@workspace:*']),
    });
    if (!r1.created) throw new Error('first createPackage must report created');
    if (!r1.packageJson.exports['./task']) throw new Error('predeclared ./task export missing');
    if (r1.packageJson.dependencies.zod !== '^4.6.7') throw new Error('default zod dep missing');

    const markerPath = path.join(tmp, 'packages/contracts/package.json');
    const mutated = { ...JSON.parse(fs.readFileSync(markerPath, 'utf8')), version: '9.9.9', marker: true };
    fs.writeFileSync(markerPath, JSON.stringify(mutated, null, 2));

    const r2 = createPackage({ rootDir: tmp, dir: 'packages/contracts', name: '@wb/contracts' });
    if (r2.created) throw new Error('second createPackage must not overwrite existing package');
    const after = JSON.parse(fs.readFileSync(markerPath, 'utf8'));
    if (after.version !== '9.9.9' || after.marker !== true) {
      throw new Error('existing package.json was overwritten on second run');
    }

    const rTsx = createPackage({ rootDir: tmp, dir: 'packages/tsp-panes', name: '@wb/tsp-panes' });
    const paneExport = rTsx.packageJson.exports['./pool-pane'];
    if (!paneExport || paneExport.source !== './src/pool-pane.tsx') {
      throw new Error('tsx subpath source condition must point to .tsx file');
    }

    let threwOnBadDir = false;
    try {
      createPackage({ rootDir: tmp, dir: '../escape', name: '@wb/bad' });
    } catch {
      threwOnBadDir = true;
    }
    if (!threwOnBadDir) throw new Error('must reject invalid package dir');

    console.log('new-package self-test OK');
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
}

function main(argv) {
  if (argv.includes('--self-test')) {
    runSelfTest();
    return;
  }
  const positional = [];
  const depsTokens = [];
  let name;
  let i = 0;
  while (i < argv.length) {
    const a = argv[i];
    if (a === '--name') {
      name = argv[i + 1];
      i += 2;
    } else if (a === '--deps') {
      i++;
      while (i < argv.length && !argv[i].startsWith('--')) {
        depsTokens.push(argv[i]);
        i++;
      }
    } else {
      positional.push(a);
      i++;
    }
  }
  const dir = positional[0];
  if (!dir) {
    console.error('Usage: node scripts/new-package.mjs <dir> --name @wb/<x> [--deps pkg@ver ...]');
    process.exit(1);
  }
  const res = createPackage({ dir, name, deps: parseDepsArg(depsTokens) });
  console.log(res.created ? `created package ${dir}` : `skipped existing ${res.pkgJsonPath}`);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    main(process.argv.slice(2));
  } catch (err) {
    console.error('new-package failed:', err instanceof Error ? err.message : String(err));
    process.exit(1);
  }
}
