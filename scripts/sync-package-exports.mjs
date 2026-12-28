#!/usr/bin/env node
/**
 * Sync or verify package.json `exports` against plan/package-exports-contract.json.
 *
 * Modes:
 *   node scripts/sync-package-exports.mjs --only packages/contracts [--only packages/policy ...]
 *   node scripts/sync-package-exports.mjs --check
 *   node scripts/sync-package-exports.mjs --self-test
 */
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  ROOT_DIR,
  expectedExportsForDir,
  listExistingPackageDirs,
  readExportsContract,
} from './lib/package-map.mjs';

export { expectedExportsForDir };

export function deepEqual(a, b) {
  if (a === b) return true;
  if (typeof a !== typeof b || a === null || b === null) return false;
  if (Array.isArray(a)) {
    if (!Array.isArray(b) || a.length !== b.length) return false;
    return a.every((v, i) => deepEqual(v, b[i]));
  }
  if (typeof a === 'object') {
    if (Array.isArray(b)) return false;
    const ka = Object.keys(a);
    const kb = Object.keys(b);
    if (ka.length !== kb.length) return false;
    return ka.every((k) => Object.prototype.hasOwnProperty.call(b, k) && deepEqual(a[k], b[k]));
  }
  return false;
}

export function syncOnly(pkgDir, rootDir = ROOT_DIR) {
  const expected = expectedExportsForDir(rootDir, pkgDir);
  if (!expected) {
    throw new Error(`No subpaths declared in plan/package-exports-contract.json for '${pkgDir}'`);
  }
  const pkgJsonPath = path.join(rootDir, pkgDir, 'package.json');
  if (!fs.existsSync(pkgJsonPath)) {
    throw new Error(`Cannot --only sync missing file ${pkgJsonPath}`);
  }
  const pkgJson = JSON.parse(fs.readFileSync(pkgJsonPath, 'utf8'));
  const prevExports = pkgJson.exports;
  pkgJson.exports = expected;
  const changed = !deepEqual(prevExports, expected);
  if (changed) {
    const tmp = `${pkgJsonPath}.${process.pid}.tmp`;
    fs.writeFileSync(tmp, `${JSON.stringify(pkgJson, null, 2)}\n`, 'utf8');
    fs.renameSync(tmp, pkgJsonPath);
  }
  return { pkgDir, changed };
}

export function checkExports(rootDir = ROOT_DIR) {
  const contract = readExportsContract(rootDir);
  const existing = listExistingPackageDirs(rootDir);
  const errors = [];
  let checked = 0;
  let skippedContract = 0;

  const contractDirs = new Set(Object.keys(contract.packages || {}));
  for (const dir of existing) {
    if (!contractDirs.has(dir)) continue; // e.g. clients/web browser static package has no Node subpath exports
    const pkgJson = JSON.parse(fs.readFileSync(path.join(rootDir, dir, 'package.json'), 'utf8'));
    const expected = expectedExportsForDir(rootDir, dir);
    checked++;
    if (!deepEqual(pkgJson.exports, expected)) {
      errors.push(
        `${dir}/package.json exports mismatch contract — run: node scripts/sync-package-exports.mjs --only ${dir}`
      );
    }
  }
  for (const dir of contractDirs) {
    if (!existing.includes(dir)) skippedContract++;
  }
  return { errors, checked, skippedContract, existingCount: existing.length };
}

function runSelfTest() {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-sync-exports-selftest-'));
  try {
    fs.mkdirSync(path.join(tmp, 'plan'), { recursive: true });
    fs.copyFileSync(
      path.join(ROOT_DIR, 'plan/package-exports-contract.json'),
      path.join(tmp, 'plan/package-exports-contract.json')
    );
    fs.copyFileSync(
      path.join(ROOT_DIR, 'plan/package-layers.json'),
      path.join(tmp, 'plan/package-layers.json')
    );
    const pkgDir = 'packages/contracts';
    const absDir = path.join(tmp, pkgDir);
    fs.mkdirSync(absDir, { recursive: true });
    const customDeps = { zod: '^4.6.7' };
    fs.writeFileSync(
      path.join(absDir, 'package.json'),
      JSON.stringify({ name: '@wb/contracts', type: 'module', dependencies: customDeps, exports: { './wrong': './wrong.js' } }, null, 2)
    );
    const before = checkExports(tmp);
    if (before.errors.length !== 1) throw new Error('self-test: expected checkExports to fail before sync');
    const r = syncOnly(pkgDir, tmp);
    if (!r.changed) throw new Error('self-test: expected syncOnly to report changed');
    const afterPkg = JSON.parse(fs.readFileSync(path.join(absDir, 'package.json'), 'utf8'));
    if (!deepEqual(afterPkg.dependencies, customDeps)) {
      throw new Error('self-test: syncOnly must preserve existing dependencies');
    }
    if (afterPkg.exports['./task']?.source !== './src/task.ts') {
      throw new Error('self-test: syncOnly did not write expected ./task export');
    }
    const after = checkExports(tmp);
    if (after.errors.length !== 0 || after.skippedContract < 1) {
      throw new Error('self-test: checkExports should pass after sync and skip uncreated packages');
    }
    const r2 = syncOnly(pkgDir, tmp);
    if (r2.changed) throw new Error('self-test: second syncOnly must be idempotent');
    console.log('sync-package-exports self-test OK');
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
}

function main(argv) {
  if (argv.includes('--self-test')) {
    runSelfTest();
    return;
  }
  const onlyDirs = [];
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === '--only' && argv[i + 1]) {
      onlyDirs.push(argv[i + 1]);
      i++;
    }
  }
  if (onlyDirs.length > 0) {
    for (const dir of onlyDirs) {
      const r = syncOnly(dir, ROOT_DIR);
      console.log(`${r.changed ? 'updated' : 'unchanged'} ${dir}/package.json exports`);
    }
    if (!argv.includes('--check')) return;
  }
  if (argv.includes('--check') || onlyDirs.length === 0) {
    const res = checkExports(ROOT_DIR);
    if (res.errors.length) {
      for (const e of res.errors) console.error('ERROR:', e);
      process.exit(1);
    }
    console.log(
      `package exports contract OK (${res.checked} scaffolded packages verified, ${res.skippedContract} contract packages not yet scaffolded skipped)`
    );
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    main(process.argv.slice(2));
  } catch (err) {
    console.error('sync-package-exports failed:', err instanceof Error ? err.message : String(err));
    process.exit(1);
  }
}
