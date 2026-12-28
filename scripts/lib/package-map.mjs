import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

export const ROOT_DIR = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');

export const VALID_PKG_DIR_RE = /^(packages|apps|clients)\/[^/]+$/;

export function readPackageLayers(rootDir = ROOT_DIR) {
  const p = path.join(rootDir, 'plan', 'package-layers.json');
  return JSON.parse(fs.readFileSync(p, 'utf8'));
}

export function readExportsContract(rootDir = ROOT_DIR) {
  const p = path.join(rootDir, 'plan', 'package-exports-contract.json');
  return JSON.parse(fs.readFileSync(p, 'utf8'));
}

let cachedExtMapRoot = null;
let cachedExtMap = null;

export function buildSubpathExtMap(rootDir = ROOT_DIR) {
  if (rootDir === cachedExtMapRoot && cachedExtMap) return cachedExtMap;
  const map = new Map();
  const tasksDir = path.join(rootDir, 'plan', 'tasks');
  if (fs.existsSync(tasksDir)) {
    for (const f of fs.readdirSync(tasksDir).filter((x) => x.endsWith('.json')).sort()) {
      const doc = JSON.parse(fs.readFileSync(path.join(tasksDir, f), 'utf8'));
      for (const t of doc.tasks || []) {
        for (const file of t.files || []) {
          const m = file.match(/^((?:packages|apps)\/[^/]+)\/src\/(.+)\.(ts|tsx)$/);
          if (!m) continue;
          if (file.includes('.test.') || file.includes('/test/')) continue;
          const sub = './' + m[2];
          const key = `${m[1]}\0${sub}`;
          if (!map.has(key) || m[3] === 'tsx') map.set(key, '.' + m[3]);
        }
      }
    }
  }
  if (rootDir === ROOT_DIR) {
    cachedExtMapRoot = rootDir;
    cachedExtMap = map;
  }
  return map;
}

export function expectedExportsForDir(rootDir, pkgDir) {
  const contract = readExportsContract(rootDir);
  const entry = contract.packages?.[pkgDir];
  if (!entry || !Array.isArray(entry.subpaths)) return null;
  const extMap = buildSubpathExtMap(rootDir);
  const out = {};
  for (const sub of entry.subpaths) {
    const ext = extMap.get(`${pkgDir}\0${sub}`) || '.ts';
    const clean = sub.replace(/^\.\//, '');
    out[sub] = {
      types: `./dist/${clean}.d.ts`,
      source: `./src/${clean}${ext}`,
      default: `./dist/${clean}.js`,
    };
  }
  return out;
}

export function buildPackageIndex(rootDir = ROOT_DIR) {
  const layers = readPackageLayers(rootDir);
  const byNpmName = new Map();
  const byDir = new Map();
  for (const [dir, info] of Object.entries(layers.packages || {})) {
    byDir.set(dir, info);
    byNpmName.set(info.npmName, { dir, ...info });
  }
  return { layers, byNpmName, byDir };
}

export function listExistingPackageDirs(rootDir = ROOT_DIR) {
  const dirs = [];
  for (const base of ['packages', 'apps', 'clients']) {
    const baseAbs = path.join(rootDir, base);
    if (!fs.existsSync(baseAbs)) continue;
    for (const entry of fs.readdirSync(baseAbs, { withFileTypes: true })) {
      if (!entry.isDirectory()) continue;
      const rel = `${base}/${entry.name}`;
      if (fs.existsSync(path.join(baseAbs, entry.name, 'package.json'))) dirs.push(rel);
    }
  }
  return dirs.sort();
}

export function isTestFilePath(relPath) {
  return /(?:^|\/)test(?:\/|$)/.test(relPath) || /\.(?:test|spec)\.[cm]?[jt]sx?$/.test(relPath);
}
