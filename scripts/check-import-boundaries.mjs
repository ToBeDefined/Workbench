#!/usr/bin/env node
/**
 * Layered import & module-boundary checker.
 * Reads plan/package-layers.json via scripts/lib/package-map.mjs (single source of truth).
 *
 * Usage:
 *   node scripts/check-import-boundaries.mjs [--root <repoRoot>]
 *   node scripts/check-import-boundaries.mjs --self-test
 */
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { builtinModules } from 'node:module';
import { fileURLToPath } from 'node:url';
import { buildPackageIndex, isTestFilePath, readExportsContract } from './lib/package-map.mjs';

const SCRIPT_PATH = fileURLToPath(import.meta.url);

const BUILTIN_SET = new Set([
  ...builtinModules,
  ...builtinModules.map((m) => `node:${m}`),
  ...builtinModules.map((m) => (m.startsWith('node:') ? m.slice(5) : m)),
]);

const FORBIDDEN_PURE_IO_BUILTINS = new Set([
  'node:fs', 'fs', 'fs/promises', 'node:fs/promises',
  'node:child_process', 'child_process',
  'node:net', 'net', 'node:dgram', 'dgram',
  'node:http', 'http', 'node:https', 'https', 'node:http2', 'http2',
  'node:sqlite', 'sqlite',
  'node:worker_threads', 'worker_threads',
  'node:cluster', 'cluster',
  'node:readline', 'readline',
]);

const TEST_ONLY_EXTERNALS = new Set(['vitest', 'fast-check']);

export function extractSpecifiers(source) {
  const out = [];
  const patterns = [
    /\bimport\s+(?:type\s+)?(?:[^'";]*?\s+from\s+)?['"]([^'"]+)['"]/g,
    /\bexport\s+(?:type\s+)?[^'"]*?\s+from\s+['"]([^'"]+)['"]/g,
    /\bimport\s*\(\s*['"]([^'"]+)['"]\s*\)/g,
    /\brequire\s*\(\s*['"]([^'"]+)['"]\s*\)/g,
  ];
  for (const re of patterns) {
    for (const m of source.matchAll(re)) {
      const spec = m[1];
      const line = source.slice(0, m.index).split('\n').length;
      out.push({ spec, line });
    }
  }
  return out;
}

function packageDirOfFile(relFile) {
  const m = relFile.match(/^(packages|apps|clients)\/([^/]+)\//);
  return m ? `${m[1]}/${m[2]}` : null;
}

export function checkFileSpecifiers({ relFile, specifiers, byDir, byNpmName, contractPackages, pkgJsonCache }) {
  const errors = [];
  const pkgDir = packageDirOfFile(relFile);
  if (!pkgDir) return errors;
  const info = byDir.get(pkgDir);
  if (!info) return errors;

  const isTest = isTestFilePath(relFile);
  const isSrc = relFile.startsWith(`${pkgDir}/src/`);

  for (const { spec, line } of specifiers) {
    const at = (msg) => errors.push(`${relFile}:${line}: ${msg}`);

    if (spec.startsWith('./') || spec.startsWith('../')) {
      const dirOfFile = path.posix.dirname(relFile);
      const resolved = path.posix.normalize(path.posix.join(dirOfFile, spec));
      if (resolved !== pkgDir && !resolved.startsWith(`${pkgDir}/`)) {
        at(`relative import '${spec}' escapes package root ${pkgDir}`);
      }
      if (/\.[cm]?tsx?$/.test(spec)) {
        at(`relative import '${spec}' must use .js ESM extension, not .ts/.tsx`);
      } else if (!/\.(?:js|mjs|cjs|json)$/.test(spec)) {
        at(`relative import '${spec}' must include explicit .js extension`);
      }
      continue;
    }

    if (BUILTIN_SET.has(spec) || spec.startsWith('node:')) {
      if (info.layer === 'client-browser' && isSrc) {
        at(`browser package (${pkgDir}) must not import node builtin '${spec}'`);
      }
      if (pkgDir === 'packages/contracts' && isSrc) {
        at(`@wb/contracts src must be zero-Node-IO contract code and must not import '${spec}'`);
      }
      if (pkgDir === 'packages/kernel' && isSrc && (FORBIDDEN_PURE_IO_BUILTINS.has(spec) || spec === 'node:fs' || spec === 'fs' || spec === 'node:fs/promises' || spec === 'fs/promises' || spec === 'node:crypto' || spec === 'crypto' || spec === 'node:os' || spec === 'os' || spec === 'node:process' || spec === 'process')) {
        at(`${pkgDir} pure domain layer must not import IO builtin '${spec}'`);
      }
      if (pkgDir === 'packages/policy' && isSrc && FORBIDDEN_PURE_IO_BUILTINS.has(spec) && !['node:fs', 'fs', 'node:fs/promises', 'fs/promises'].includes(spec)) {
        at(`${pkgDir} policy layer must not import process/network/db IO builtin '${spec}' (path realpath via node:fs allowed)`);
      }
      continue;
    }

    if (spec.startsWith('@wb/') || spec.startsWith('@workbench/')) {
      const parts = spec.split('/');
      if (parts.length < 3 || !parts[2]) {
        at(`internal package root import '${spec}' forbidden; import a public subpath like ${pkgDir === 'packages/contracts' ? '@wb/contracts/task' : '@wb/<pkg>/<sub>'}`);
        continue;
      }
      const targetNpm = `${parts[0]}/${parts[1]}`;
      const subPath = `./${parts.slice(2).join('/')}`;
      if (subPath === './src' || subPath.startsWith('./src/')) {
        at(`deep private src import '${spec}' forbidden; use package exports subpath`);
        continue;
      }
      const target = byNpmName.get(targetNpm);
      if (!target) {
        at(`unknown internal package '${targetNpm}' in import '${spec}'`);
        continue;
      }
      if (target.dir.startsWith('apps/') || target.dir.startsWith('clients/')) {
        at(`must not import app or client package '${targetNpm}' from '${pkgDir}'`);
        continue;
      }
      if (info.layer === 'client-browser' && isSrc) {
        at(`browser package (${pkgDir}) must not import internal package '${targetNpm}' at runtime`);
        continue;
      }
      if (target.testOnly && !isTest) {
        at(`testOnly package '${targetNpm}' may only be imported from test files`);
        continue;
      }
      if (target.dir !== pkgDir) {
        if (Array.isArray(info.allowedDependencies) && !info.allowedDependencies.includes(targetNpm)) {
          at(`${info.npmName} (${pkgDir}) is not allowed to import ${targetNpm} per plan/package-layers.json`);
          continue;
        }
      }

      if (contractPackages && contractPackages[target.dir] && !contractPackages[target.dir].subpaths.includes(subPath)) {
        at(`subpath '${subPath}' of '${targetNpm}' is not predeclared in plan/package-exports-contract.json`);
      }

      if (target.dir !== pkgDir) {
        const importerPkg = getPkgJson(pkgDir, pkgJsonCache);
        if (importerPkg) {
          const inProd = Boolean(
            (importerPkg.dependencies && importerPkg.dependencies[targetNpm]) ||
            (importerPkg.peerDependencies && importerPkg.peerDependencies[targetNpm])
          );
          const inDev = Boolean(importerPkg.devDependencies && importerPkg.devDependencies[targetNpm]);
          if (!inProd && !(isTest && inDev)) {
            at(`import of '${targetNpm}' is not declared in ${pkgDir}/package.json ${isTest ? 'dependencies/devDependencies' : 'dependencies'} (required for pnpm strict resolution)`);
          }
        }
      }
      continue;
    }

    // External npm dependency
    const parts = spec.split('/');
    const extName = spec.startsWith('@') ? parts.slice(0, 2).join('/') : parts[0];
    if (!extName || extName.startsWith('.')) continue;

    if (TEST_ONLY_EXTERNALS.has(extName)) {
      if (isSrc) {
        at(`test-only library '${extName}' imported in production src file`);
      }
      continue;
    }
    const importerPkg = getPkgJson(pkgDir, pkgJsonCache);
    if (importerPkg) {
      const declared =
        (importerPkg.dependencies && importerPkg.dependencies[extName]) ||
        (importerPkg.devDependencies && importerPkg.devDependencies[extName]) ||
        (importerPkg.peerDependencies && importerPkg.peerDependencies[extName]);
      if (!declared) {
        at(`external package '${extName}' is not declared in ${pkgDir}/package.json dependencies`);
      }
    }
  }
  return errors;
}

function getPkgJson(pkgDir, cache) {
  if (!cache.rootDir) return null;
  if (cache.map.has(pkgDir)) return cache.map.get(pkgDir);
  const p = path.join(cache.rootDir, pkgDir, 'package.json');
  const val = fs.existsSync(p) ? JSON.parse(fs.readFileSync(p, 'utf8')) : null;
  cache.map.set(pkgDir, val);
  return val;
}

function walkSourceFiles(dirAbs, rootDir) {
  const out = [];
  if (!fs.existsSync(dirAbs)) return out;
  for (const entry of fs.readdirSync(dirAbs, { withFileTypes: true })) {
    if (entry.name === 'node_modules' || entry.name === 'dist' || entry.name === '.git') continue;
    const p = path.join(dirAbs, entry.name);
    if (entry.isDirectory()) out.push(...walkSourceFiles(p, rootDir));
    else if (/\.[cm]?[jt]sx?$/.test(entry.name) && !entry.name.endsWith('.d.ts')) {
      out.push(path.relative(rootDir, p).split(path.sep).join('/'));
    }
  }
  return out;
}

export function runBoundaryCheck(rootDir) {
  const { byDir, byNpmName } = buildPackageIndex(rootDir);
  const contractPackages = readExportsContract(rootDir).packages || {};
  const pkgJsonCache = { rootDir, map: new Map() };
  const files = [];
  for (const pkgDir of byDir.keys()) {
    files.push(...walkSourceFiles(path.join(rootDir, pkgDir, 'src'), rootDir));
    files.push(...walkSourceFiles(path.join(rootDir, pkgDir, 'test'), rootDir));
  }
  const errors = [];
  for (const relFile of files) {
    const content = fs.readFileSync(path.join(rootDir, relFile), 'utf8');
    const specs = extractSpecifiers(content);
    errors.push(
      ...checkFileSpecifiers({ relFile, specifiers: specs, byDir, byNpmName, contractPackages, pkgJsonCache })
    );
  }
  return { checkedFiles: files.length, errors };
}

function runSelfTest() {
  const scriptSelf = SCRIPT_PATH;
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-boundary-selftest-'));
  try {
    const setupFixture = (srcContent) => {
      fs.rmSync(tmp, { recursive: true, force: true });
      fs.mkdirSync(path.join(tmp, 'plan'), { recursive: true });
      fs.cpSync(path.join(path.dirname(SCRIPT_PATH), '../plan/package-layers.json'), path.join(tmp, 'plan/package-layers.json'));
      fs.cpSync(path.join(path.dirname(SCRIPT_PATH), '../plan/package-exports-contract.json'), path.join(tmp, 'plan/package-exports-contract.json'));
      fs.mkdirSync(path.join(tmp, 'packages/policy/src'), { recursive: true });
      fs.writeFileSync(
        path.join(tmp, 'packages/policy/package.json'),
        JSON.stringify({ name: '@wb/policy', type: 'module', dependencies: { zod: '^4.6.7', '@wb/contracts': 'workspace:*' } })
      );
      fs.writeFileSync(path.join(tmp, 'packages/policy/src/sample.ts'), srcContent);
    };

    // 1. Valid cross-package public subpath import -> exit 0
    setupFixture(`import { z } from 'zod';\nimport type { Result } from '@wb/contracts/result';\nexport const x: Result<number> = { ok: true, value: 1 };\nexport const v = z.string();\n`);
    const okRun = spawnSync(process.execPath, [scriptSelf, '--root', tmp], { encoding: 'utf8' });
    if (okRun.status !== 0) {
      throw new Error(`self-test: valid fixture should exit 0, got ${okRun.status}: ${okRun.stderr}`);
    }

    // 2. Violating imports (layer violation, bare root, deep src, node:fs in policy, testkit in src, undeclared external) -> non-zero
    setupFixture([
      `import fs from 'node:fs';`,
      `import x from '@wb/contracts';`,
      `import y from '@wb/contracts/src/internal';`,
      `import { z } from '@wb/storage/zod-helper';`,
      `import { something } from '@wb/testkit/helpers';`,
      `import p from 'left-pad';`,
      `console.log(fs, x, y, z, p, something);`,
      '',
    ].join('\n'));
    // Fix storage subpath to an actually predeclared one so this test specifically tests layer rule on @wb/storage
    const policyFile = path.join(tmp, 'packages/policy/src/sample.ts');
    let txt = fs.readFileSync(policyFile, 'utf8');
    const storageSubs = JSON.parse(fs.readFileSync(path.join(tmp, 'plan/package-exports-contract.json'), 'utf8')).packages['packages/storage'].subpaths[0];
    txt = txt.replace('@wb/storage/zod-helper', '@wb/storage' + storageSubs.slice(1));
    fs.writeFileSync(policyFile, txt);

    const badRun = spawnSync(process.execPath, [scriptSelf, '--root', tmp], { encoding: 'utf8' });
    if (badRun.status === 0) {
      throw new Error('self-test: violating fixture must return non-zero exit code');
    }
    if (!badRun.stderr.includes('node:fs') || !badRun.stderr.includes('not allowed to import @wb/storage')) {
      throw new Error(`self-test: violation report missing expected reasons:\n${badRun.stderr}`);
    }

    // 3. Contracts src importing node:* -> violation
    setupFixture(`import { randomUUID } from 'node:crypto';\nexport const id = randomUUID;\n`);
    fs.rmSync(path.join(tmp, 'packages/policy'), { recursive: true, force: true });
    fs.mkdirSync(path.join(tmp, 'packages/contracts/src'), { recursive: true });
    fs.writeFileSync(path.join(tmp, 'packages/contracts/package.json'), JSON.stringify({ name: '@wb/contracts', type: 'module', dependencies: { zod: '^4.6.7' } }));
    fs.writeFileSync(path.join(tmp, 'packages/contracts/src/ids.ts'), `import { randomUUID } from 'node:crypto';\nexport const id = randomUUID;\n`);
    const contractBad = spawnSync(process.execPath, [scriptSelf, '--root', tmp], { encoding: 'utf8' });
    if (contractBad.status === 0) {
      throw new Error('self-test: contracts src importing node:crypto must be rejected');
    }

    console.log('check-import-boundaries self-test OK');
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
}

function main(argv) {
  if (argv.includes('--self-test')) {
    runSelfTest();
    return;
  }
  const rootIdx = argv.indexOf('--root');
  const rootDir = rootIdx !== -1 && argv[rootIdx + 1] ? path.resolve(argv[rootIdx + 1]) : path.resolve(path.dirname(SCRIPT_PATH), '..');
  const t0 = performance.now();
  const { checkedFiles, errors } = runBoundaryCheck(rootDir);
  const elapsed = (performance.now() - t0).toFixed(1);
  if (errors.length) {
    for (const e of errors) console.error('BOUNDARY ERROR:', e);
    console.error(`Import boundary check failed: ${errors.length} violation(s) across ${checkedFiles} files (${elapsed}ms)`);
    process.exit(1);
  }
  console.log(`Import boundary check OK: ${checkedFiles} files checked in ${elapsed}ms, 0 violations.`);
}

if (process.argv[1] && path.resolve(process.argv[1]) === SCRIPT_PATH) {
  main(process.argv.slice(2));
}
