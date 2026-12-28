#!/usr/bin/env node
/**
 * Read-only architecture & data-schema consistency audit.
 * Complements validate-and-render.mjs (DAG/files) by checking cross-package layers,
 * predeclared exports coverage, config single-source naming, UI mockup implementation
 * ownership, Control spec registry ancestry, SQL EXPLAIN plans, and main doc sync markers.
 *
 * Usage: node scripts/plan/audit-architecture.mjs
 */
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { DatabaseSync } from 'node:sqlite';
import { loadBacklog, analyzeBacklog } from './validate-and-render.mjs';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const readJson = (rel) => JSON.parse(fs.readFileSync(path.join(ROOT, rel), 'utf8'));
const readText = (rel) => fs.readFileSync(path.join(ROOT, rel), 'utf8');
const exists = (rel) => fs.existsSync(path.join(ROOT, rel));

const errors = [];
const warnings = [];
const err = (msg) => errors.push(msg);

const { meta, tasks } = loadBacklog(ROOT);
const analysis = analyzeBacklog(meta, tasks);
if (analysis.errors.length) {
  for (const e of analysis.errors) err(`[dag] ${e}`);
}

const layersDoc = readJson('plan/package-layers.json');
const layerPkgs = layersDoc.packages || {};
const exportsContract = readJson('plan/package-exports-contract.json').packages || {};

// ---------- 1. Package dir & npm name mapping ----------
const npmToDir = {};
for (const [dir, info] of Object.entries(layerPkgs)) {
  if (!info.npmName || !info.layer) err(`[layers] ${dir} missing npmName or layer`);
  if (npmToDir[info.npmName]) err(`[layers] duplicate npmName ${info.npmName} in ${npmToDir[info.npmName]} and ${dir}`);
  npmToDir[info.npmName] = dir;
}
const dirsInFiles = new Set();
for (const t of tasks) {
  for (const f of t.files || []) {
    const m = f.match(/^(packages|apps|clients)\/([^/]+)\//);
    if (m) dirsInFiles.add(`${m[1]}/${m[2]}`);
  }
}
for (const d of dirsInFiles) if (!layerPkgs[d]) err(`[layers] package dir ${d} touched by tasks is missing from plan/package-layers.json`);
for (const d of Object.keys(layerPkgs)) if (!dirsInFiles.has(d)) warnings.push(`[layers] plan/package-layers.json entry ${d} is not touched by any current task files`);

const validPackageNames = new Set([...Object.values(layerPkgs).map((p) => p.npmName), '@workbench/root']);
for (const t of tasks) {
  for (const p of t.packages || []) {
    if (!validPackageNames.has(p)) err(`[packages-field] ${t.id} has invalid/non-npm package name '${p}' in packages[] (only mapped @wb/* or @workbench/root allowed)`);
  }
}

// package.json & tsconfig.json explicit ownership for every package dir with TS sources
const filesSetByTask = new Map(tasks.map((t) => [t.id, new Set(t.files || [])]));
for (const dir of [...dirsInFiles].sort()) {
  const hasPkgJson = tasks.some((t) => (t.files || []).includes(`${dir}/package.json`));
  if (!hasPkgJson) err(`[package-json] directory ${dir} has no task listing '${dir}/package.json' explicitly in files[]`);
  const hasTsSrc = tasks.some((t) => (t.files || []).some((f) => f.startsWith(`${dir}/src/`) && (f.endsWith('.ts') || f.endsWith('.tsx'))));
  if (hasTsSrc) {
    const hasTsconfig = tasks.some((t) => (t.files || []).includes(`${dir}/tsconfig.json`));
    if (!hasTsconfig) err(`[tsconfig] TS package ${dir} has no task listing '${dir}/tsconfig.json' explicitly in files[]`);
  }
}

// ---------- 2. Exports contract parity & subpath references ----------
function computeExpectedExports(allTasks) {
  const packages = {};
  for (const t of allTasks) {
    for (const f of t.files || []) {
      if (!f.startsWith('packages/') && !f.startsWith('apps/')) continue;
      if (f.endsWith('/**') || (!f.endsWith('.ts') && !f.endsWith('.tsx'))) continue;
      if (f.includes('.test.') || f.includes('/test/') || f.includes('test-fixtures')) continue;
      const parts = f.split('/');
      if (parts[2] !== 'src') continue;
      const rel = parts.slice(3).join('/');
      if (parts[0] === 'apps' && (rel.startsWith('commands/') || rel.startsWith('routes/'))) continue;
      const sub = './' + rel.replace(/\.tsx?$/, '');
      const pkgDir = parts.slice(0, 2).join('/');
      (packages[pkgDir] ||= new Set()).add(sub);
    }
  }
  const out = {};
  for (const k of Object.keys(packages).sort()) out[k] = { subpaths: [...packages[k]].sort() };
  return out;
}
const expectedExports = computeExpectedExports(tasks);
if (JSON.stringify(expectedExports) !== JSON.stringify(exportsContract)) {
  err('[exports-contract] plan/package-exports-contract.json differs from tasks files ownership — regenerate it from plan/tasks/*.json');
}

const subRe = /@(?:wb|workbench)\/[a-z0-9-]+\/[a-z0-9/_-]+/g;
let subRefsChecked = 0;
for (const t of tasks) {
  const text = JSON.stringify({ i: t.interfaces, s: t.steps, ts: t.tests, a: t.acceptance });
  for (const m of text.matchAll(subRe)) {
    const full = m[0];
    const secondSlash = full.indexOf('/', full.indexOf('/') + 1);
    const pkgName = full.slice(0, secondSlash);
    const sub = '.' + full.slice(secondSlash);
    const dir = npmToDir[pkgName];
    if (!dir) {
      err(`[cross-pkg-subpath] ${t.id} references '${full}' whose package '${pkgName}' is not mapped in package-layers.json`);
      continue;
    }
    if (dir.startsWith('clients/')) continue; // client packages are not Node subpath imports
    subRefsChecked++;
    if (!exportsContract[dir] || !exportsContract[dir].subpaths.includes(sub)) {
      err(`[cross-pkg-subpath] ${t.id} references '${full}' (${dir} -> '${sub}') not predeclared in plan/package-exports-contract.json`);
    }
  }
}

// ---------- 3. Layer dependency DAG & source import rules ----------
{
  const nonApps = Object.values(layerPkgs).filter((p) => Array.isArray(p.allowedDependencies));
  const byName = new Map(nonApps.map((p) => [p.npmName, p]));
  const indeg = new Map(nonApps.map((p) => [p.npmName, 0]));
  for (const p of nonApps) for (const d of p.allowedDependencies) {
    if (!byName.has(d)) err(`[layer-deps] ${p.npmName} allowedDependencies references unknown package ${d}`);
    else indeg.set(p.npmName, indeg.get(p.npmName) + 1);
  }
  const q = [...indeg.entries()].filter(([, v]) => v === 0).map(([k]) => k);
  let seen = 0;
  while (q.length) {
    const cur = q.shift(); seen++;
    for (const p of nonApps) {
      if (p.allowedDependencies.includes(cur)) {
        indeg.set(p.npmName, indeg.get(p.npmName) - 1);
        if (indeg.get(p.npmName) === 0) q.push(p.npmName);
      }
    }
  }
  if (seen !== nonApps.length) err('[layer-deps] package-layers.json allowedDependencies graph contains a cycle');

  const assertDeps = (npm, expected) => {
    const info = Object.values(layerPkgs).find((p) => p.npmName === npm);
    if (!info || JSON.stringify(info.allowedDependencies) !== JSON.stringify(expected)) {
      err(`[layer-redline] ${npm} allowedDependencies must be ${JSON.stringify(expected)}`);
    }
  };
  assertDeps('@wb/contracts', []);
  assertDeps('@wb/kernel', ['@wb/contracts']);
  assertDeps('@wb/policy', ['@wb/contracts']);
  assertDeps('@wb/storage', ['@wb/contracts']);
  for (const [dir, info] of Object.entries(layerPkgs)) {
    if (Array.isArray(info.allowedDependencies)) {
      for (const d of info.allowedDependencies) if (d.startsWith('@wb/workbench') || d === '@wb/wb') err(`[layer-deps] non-app package ${info.npmName} must not depend on app ${d}`);
    }
  }
}

// Scan any implemented source files (none at planning stage; becomes active automatically once code exists)
function walkFiles(dir) {
  if (!fs.existsSync(dir)) return [];
  const out = [];
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    if (e.name === 'node_modules' || e.name === 'dist' || e.name === '.git') continue;
    const p = path.join(dir, e.name);
    if (e.isDirectory()) out.push(...walkFiles(p));
    else if (/\.(ts|tsx)$/.test(e.name)) out.push(p);
  }
  return out;
}
let scannedSrcFiles = 0;
for (const pkgBase of ['packages', 'apps']) {
  const baseAbs = path.join(ROOT, pkgBase);
  if (!fs.existsSync(baseAbs)) continue;
  for (const sub of fs.readdirSync(baseAbs)) {
    const dirAbs = path.join(baseAbs, sub);
    if (!fs.statSync(dirAbs).isDirectory()) continue;
    const pkgDir = `${pkgBase}/${sub}`;
    const info = layerPkgs[pkgDir];
    if (!info) continue;
    for (const fileAbs of walkFiles(dirAbs)) {
      const relToPkg = path.relative(dirAbs, fileAbs);
      if (relToPkg.startsWith('test-fixtures') || relToPkg.startsWith('fixtures')) continue;
      const isTest = relToPkg.startsWith('test/') || relToPkg.includes('.test.') || relToPkg.includes('.spec.');
      scannedSrcFiles++;
      const content = fs.readFileSync(fileAbs, 'utf8');
      const imports = [];
      for (const m of content.matchAll(/(?:from\s+|import\s*\(\s*)['"](@(?:wb|workbench)\/[^'"]+)['"]/g)) imports.push(m[1]);
      for (const imp of imports) {
        const parts = imp.split('/');
        const impPkgName = parts.slice(0, 2).join('/');
        const subPath = '.' + imp.slice(imp.indexOf('/', imp.indexOf('/') + 1));
        if (impPkgName === info.npmName) continue; // self import (should use relative, non-fatal here)
        if (impPkgName.startsWith('@workbench/')) {
          if (info.layer === 'client-browser' && impPkgName !== info.npmName) err(`[src-import] ${pkgDir} imports unexpected package ${imp}`);
          continue;
        }
        if (parts.length < 3) {
          err(`[src-import] ${pkgDir} imports bare package root '${imp}' without explicit public subpath`);
          continue;
        }
        const targetDir = npmToDir[impPkgName];
        if (!targetDir) { err(`[src-import] ${pkgDir} imports unknown package ${impPkgName}`); continue; }
        if (targetDir.startsWith('apps/')) err(`[src-import] ${pkgDir} must never import app package ${impPkgName}`);
        if (layerPkgs[targetDir]?.testOnly && !isTest) err(`[src-import] production file ${relToPkg} imports testOnly package ${impPkgName}`);
        if (Array.isArray(info.allowedDependencies) && !info.allowedDependencies.includes(impPkgName)) {
          err(`[src-import] ${info.npmName} is not allowed to import ${impPkgName} per plan/package-layers.json (file ${relToPkg})`);
        }
        if (!subPath.startsWith('./') || subPath === '.') continue;
        if (exportsContract[targetDir] && !exportsContract[targetDir].subpaths.includes(subPath)) {
          err(`[src-import] ${pkgDir} imports '${imp}' whose subpath '${subPath}' is not predeclared in package-exports-contract.json`);
        }
      }
    }
  }
}

// ---------- 4. Config filename single source ----------
const legacyReadRe = /(?:读取|读|加载|解析)\s*`?(?:\.?\/?workbench(?:\.project)?\.yaml)`?/g;
for (const t of tasks) {
  const text = JSON.stringify({ i: t.interfaces, s: t.steps });
  const hits = text.match(legacyReadRe) || [];
  const realHits = hits.filter((h) => !h.includes('.workbench.yml'));
  if (realHits.length) err(`[config-naming] ${t.id} still describes reading legacy yaml filename (${realHits.join(', ')}) — must use .workbench.yml`);
}

// ---------- 5. HTML mockups -> implementing UI tasks ownership ----------
for (const f of fs.readdirSync(path.join(ROOT, 'docs/design/assets/js')).filter((f) => /^mockups-.*\.js$/.test(f))) {
  await import(path.join(ROOT, 'docs/design/assets/js', f));
}
const mockups = globalThis.WB_MOCKUPS || [];
const MOCKUP_IMPLEMENTERS = {
  'tern-desktop': { tasks: ['M2-PLG-01', 'M2-TSP-01'], note: 'Luau Mission Control + TSX pane' },
  'native-diff': { tasks: ['M2-PLG-03', 'M4-VWR-03'], note: 'native diff annotation & window review' },
  'tsp-cockpit': { tasks: ['M2-TSP-02', 'M2-TSP-03'], note: 'cockpit TSP pane' },
  'remote-web': { tasks: ['M5-WUI-01'], note: 'clients/web views' },
  'omp-native': { external: 'omp native TSP rendered by Tern (role omp.session), no workbench pane file required' },
  'pool-dashboard': { tasks: ['M3-LPB-01'], note: 'TSX TSP pool pane + pane CLI kind' },
};
const knownIds = new Set(tasks.map((t) => t.id));
for (const m of mockups) {
  const map = MOCKUP_IMPLEMENTERS[m.id];
  if (!map) { err(`[ui-ownership] HTML mockup '${m.id}' has no entry in MOCKUP_IMPLEMENTERS audit map`); continue; }
  if (map.external) continue;
  const alive = (map.tasks || []).filter((id) => knownIds.has(id));
  if (!alive.length) err(`[ui-ownership] mockup '${m.id}' implementer tasks missing: ${map.tasks.join(', ')}`);
  if (m.id === 'pool-dashboard') {
    const t = analysis.byId.get('M3-LPB-01');
    if (!t || !t.files.includes('packages/tsp-panes/src/pool-pane.tsx')) err('[ui-ownership] pool-dashboard requires M3-LPB-01 to own packages/tsp-panes/src/pool-pane.tsx');
    if (!t || !t.files.includes('apps/wb/src/commands/pane.ts')) err('[ui-ownership] M3-LPB-01 must also own apps/wb/src/commands/pane.ts for --kind pool');
  }
}

// ---------- 6. Control specs must have a downstream registry.ts owner ----------
function hasSelfOrDownstreamTask(fromId, predicate) {
  const startTask = analysis.byId.get(fromId);
  if (startTask && predicate(startTask)) return true;
  const seen = new Set([fromId]);
  const q = [fromId];
  while (q.length) {
    const cur = q.shift();
    for (const childId of analysis.children.get(cur) || []) {
      if (seen.has(childId)) continue;
      seen.add(childId);
      const t = analysis.byId.get(childId);
      if (t && predicate(t)) return true;
      q.push(childId);
    }
  }
  return false;
}
for (const t of tasks) {
  for (const f of t.files || []) {
    const m = f.match(/^packages\/contracts\/src\/control\/([a-z0-9-]+)\.ts$/);
    if (!m || m[1] === 'registry') continue;
    const downstreamRegistry = hasSelfOrDownstreamTask(t.id, (u) => (u.files || []).includes('packages/contracts/src/control/registry.ts'));
    if (!downstreamRegistry) {
      err(`[control-registry] ${t.id} creates control/${m[1]}.ts but neither ${t.id} nor any downstream task (transitively depending on ${t.id}) owns control/registry.ts — specs would never be merged into registry`);
    }
  }
}

let sqlExplainCasesTotal = 0;
// ---------- 7. SQL EXPLAIN QUERY PLAN hard rules (no full SCAN on hot/poll/TTL/GC paths) ----------
{
  const sql = readText('packages/storage/migrations/001_core.sql');
  const db = new DatabaseSync(':memory:');
  db.exec('PRAGMA foreign_keys = ON;');
  db.exec('BEGIN IMMEDIATE;');
  db.exec(sql);
  db.exec('COMMIT;');
  const tables = db.prepare("SELECT count(*) c FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE 'events_fts_%'").get().c;
  if (tables !== 28) err(`[sql] expected 28 logical tables in 001_core.sql, got ${tables}`);
  const trig = db.prepare("SELECT count(*) c FROM sqlite_master WHERE type='trigger' AND name='events_fts_ad'").get().c;
  if (trig !== 1) err('[sql] missing trigger events_fts_ad');

  const cases = [
    ['outbox pending claim', "SELECT id FROM outbox WHERE lane = ? AND status = 'pending' AND not_before <= ? ORDER BY not_before ASC LIMIT ?"],
    ['outbox expired lease reap', "SELECT id FROM outbox WHERE lane = ? AND status = 'leased' AND lease_expires_at < ? ORDER BY lease_expires_at ASC LIMIT ?"],
    ['TTL outbox done-group', "SELECT id FROM outbox WHERE status IN ('done','cancelled','orphaned') AND updated_at < ? LIMIT 1000"],
    ['TTL outbox failed', "SELECT id FROM outbox WHERE status = 'failed' AND updated_at < ? LIMIT 1000"],
    ['TTL inbox_dedup', 'SELECT rowid FROM inbox_dedup WHERE received_at < ? LIMIT 1000'],
    ['TTL command_receipts', "SELECT command_id FROM command_receipts WHERE status IN ('committed','failed') AND updated_at < ? LIMIT 1000"],
    ['TTL managed_processes', 'SELECT id FROM managed_processes WHERE ended_at IS NOT NULL AND ended_at < ? LIMIT 1000'],
    ['TTL resource_leases', 'SELECT id FROM resource_leases WHERE released_at IS NOT NULL AND released_at < ? LIMIT 1000'],
    ['GC candidates', 'SELECT a.sha256 FROM artifacts a WHERE a.created_at < ? AND (a.keep_until IS NULL OR a.keep_until < ?) AND NOT EXISTS (SELECT 1 FROM artifact_links l WHERE l.sha256 = a.sha256) LIMIT ?'],
    ['events page by thread', 'SELECT seq, event_id FROM events WHERE thread_id = ? AND seq > ? ORDER BY seq ASC LIMIT ?'],
    ['active path leases', 'SELECT resource_key FROM resource_leases WHERE released_at IS NULL AND canonical_path IS NOT NULL'],
    ['orphan link sweep', "SELECT l.rowid FROM artifact_links l WHERE l.owner_kind = 'job' AND NOT EXISTS (SELECT 1 FROM jobs h WHERE h.id = l.owner_id) LIMIT 1000"],
  ];
  for (const [label, q] of cases) {
    const details = db.prepare('EXPLAIN QUERY PLAN ' + q).all().map((r) => r.detail).join(' | ');
    if (details.includes('SCAN ')) err(`[sql-plan] '${label}' performs full SCAN -> ${details}`);
  }
  const ftsPlan = db.prepare('EXPLAIN QUERY PLAN SELECT rowid FROM events_fts WHERE events_fts MATCH ? ORDER BY rowid DESC LIMIT ?').all().map((r) => r.detail).join(' | ');
  if (!/VIRTUAL TABLE INDEX \d+:M/.test(ftsPlan)) err(`[sql-plan] FTS MATCH constraint not used by planner -> ${ftsPlan}`);

  // 005_remote.sql: run on top of 001 twice inside transactions (idempotency + 39 logical tables + atomic consumes)
  const sql005 = readText('packages/storage/migrations/005_remote.sql');
  db.exec('BEGIN IMMEDIATE;');
  db.exec(sql005);
  db.exec('COMMIT;');
  db.exec('BEGIN IMMEDIATE;');
  db.exec(sql005);
  db.exec('COMMIT;');
  const totalLogical = db.prepare("SELECT count(*) c FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE 'events_fts_%'").get().c;
  if (totalLogical !== 39) err(`[sql005] expected 39 logical tables after 001+005 (28+11), got ${totalLogical}`);
  const expected005 = [
    'principals', 'pairing_invites', 'remote_sessions', 'ws_tickets', 'dpop_replay_proofs',
    'webauthn_credentials', 'remote_resource_owners', 'remote_object_grants', 'remote_runners',
    'remote_audit_log', 'distributed_leases',
  ];
  for (const name of expected005) {
    if (!db.prepare("SELECT 1 FROM sqlite_master WHERE type='table' AND name=?").get(name)) err(`[sql005] missing table ${name}`);
  }
  const nowMs = 1_700_000_000_000;
  db.prepare('INSERT INTO principals (id, account_id, kind, display_name, created_at) VALUES (?,?,?,?,?)').run('p-audit', 'acct-audit', 'human', 'audit', nowMs);
  db.prepare('INSERT INTO pairing_invites (token_hash, created_by, account_id, expires_at, created_at) VALUES (?,?,?,?,?)').run('inv-hash-audit', 'p-audit', 'acct-audit', nowMs + 600_000, nowMs);
  const consumeStmt = db.prepare('UPDATE pairing_invites SET used_at = ?, used_by = ? WHERE token_hash = ? AND used_at IS NULL AND revoked_at IS NULL AND expires_at > ? AND attempt_count < max_attempts');
  if (consumeStmt.run(nowMs + 1, 'p-consumer', 'inv-hash-audit', nowMs + 1).changes !== 1) err('[sql005] first atomic invite consume did not change 1 row');
  if (consumeStmt.run(nowMs + 2, 'p-attacker', 'inv-hash-audit', nowMs + 2).changes !== 0) err('[sql005] second invite consume succeeded (not atomic single-use)');
  db.prepare("INSERT INTO remote_sessions (id, principal_id, account_id, token_hash, csrf_secret_hash, auth_method, authz_version, auth_time, expires_at, idle_expires_at, last_seen_at, created_at) VALUES ('s-audit','p-audit','acct-audit','th-audit','ch-audit','pair-invite',1,?,?,?,?,?)").run(nowMs, nowMs + 28_800_000, nowMs + 900_000, nowMs, nowMs);
  db.prepare('INSERT INTO ws_tickets (ticket_hash, principal_id, session_id, expires_at, created_at) VALUES (?,?,?,?,?)').run('ws-hash-audit', 'p-audit', 's-audit', nowMs + 30_000, nowMs);
  const wsConsume = db.prepare('UPDATE ws_tickets SET used_at = ? WHERE ticket_hash = ? AND used_at IS NULL AND expires_at > ?');
  if (wsConsume.run(nowMs + 1, 'ws-hash-audit', nowMs + 1).changes !== 1 || wsConsume.run(nowMs + 2, 'ws-hash-audit', nowMs + 2).changes !== 0) {
    err('[sql005] ws_tickets conditional UPDATE is not atomic single-use');
  }
  const cases005 = [
    ['active invite count by creator', 'SELECT count(*) FROM pairing_invites WHERE created_by = ? AND used_at IS NULL AND revoked_at IS NULL AND expires_at > ?'],
    ['expired active sessions', 'SELECT id FROM remote_sessions WHERE revoked_at IS NULL AND expires_at <= ? LIMIT 100'],
    ['idle expired sessions', 'SELECT id FROM remote_sessions WHERE revoked_at IS NULL AND idle_expires_at <= ? LIMIT 100'],
    ['live ws tickets expiry', 'SELECT ticket_hash FROM ws_tickets WHERE used_at IS NULL AND expires_at < ? LIMIT 1000'],
    ['expired dpop replay purge', 'SELECT rowid FROM dpop_replay_proofs WHERE expires_at < ? LIMIT 1000'],
    ['audit risk filter', 'SELECT id FROM remote_audit_log WHERE risk_class = ? AND ts >= ? AND outcome != ? ORDER BY ts DESC LIMIT ?'],
    ['owners by account', 'SELECT resource_id FROM remote_resource_owners WHERE owner_account_id = ? AND resource_kind = ?'],
    ['grants by resource', 'SELECT grantee_account_id FROM remote_object_grants WHERE resource_kind = ? AND resource_id = ?'],
  ];
  for (const [label, q] of cases005) {
    const nParams = q.split('?').length - 1;
    const details = db.prepare('EXPLAIN QUERY PLAN ' + q).all(...Array(nParams).fill(nowMs)).map((r) => r.detail).join(' | ');
    if (details.includes('SCAN ')) err(`[sql-plan-005] '${label}' performs full SCAN -> ${details}`);
  }
  if (db.prepare('PRAGMA foreign_key_check').all().length !== 0) err('[sql005] foreign_key_check returned violations');
  // 006_hot_query_indexes.sql: additive indexes only (no new tables), idempotent, and hot RunService queries must not SCAN.
  const sql006 = readText('packages/storage/migrations/006_hot_query_indexes.sql');
  db.exec('BEGIN IMMEDIATE;');
  db.exec(sql006);
  db.exec('COMMIT;');
  db.exec('BEGIN IMMEDIATE;');
  db.exec(sql006);
  db.exec('COMMIT;');

  const hotIndexCases = [
    ['run-service session_bindings by task', 'SELECT id, session_file_path FROM session_bindings WHERE task_id = ? ORDER BY updated_at DESC LIMIT ?', 2],
    ['run-service worktrees by owner task', "SELECT id, root_path FROM worktrees WHERE owner_task_id = ? AND status != 'removed' ORDER BY updated_at DESC LIMIT 1", 1],
    ['run-service live outbox count', "SELECT COUNT(*) FROM outbox WHERE status IN ('pending', 'leased')", 0],
    ['run-service running jobs count', "SELECT COUNT(*) FROM jobs WHERE status = 'running'", 0],
  ];
  for (const [label, q, nParams] of hotIndexCases) {
    const details = db.prepare('EXPLAIN QUERY PLAN ' + q).all(...Array(nParams).fill('x')).map((r) => r.detail).join(' | ');
    if (details.includes('SCAN ') || !details.includes('SEARCH')) err(`[sql-plan-006] '${label}' does not use index SEARCH -> ${details}`);
  }
  sqlExplainCasesTotal = cases.length + cases005.length + hotIndexCases.length;
  if (db.prepare('PRAGMA integrity_check').get().integrity_check !== 'ok') err('[sql006] integrity_check failed');
  db.close();
}

// ---------- 8. Main architecture doc sync markers (kept true once main doc is reconciled) ----------
{
  const arch = readText('docs/architecture/workbench-architecture.md');
  const freeze = readText('docs/plan/contracts/interface-freeze.md');
  const mustNotInArch = [
    ['native-sidecar-client/', 'stale package dir native-sidecar-client/ in repo tree'],
    ['React 19 + Vite', 'undecided Web stack alternative React 19 + Vite (decided: zero-dep vanilla .js ESM)'],
    ['workbench.project.yaml', 'legacy config filename workbench.project.yaml'],
    ['`workbench.yaml`', 'legacy inline code config filename `workbench.yaml`'],
    ['p95 `< 5 ms`', 'old SLO p95 < 5 ms inconsistent with unified p95 ≤ 3 ms'],
  ];
  for (const [needle, why] of mustNotInArch) if (arch.includes(needle)) err(`[main-doc] workbench-architecture.md contains ${why}: ${needle}`);
  if (!freeze.includes('## 12.')) err('[freeze-doc] interface-freeze.md must contain §12 architecture consolidation & performance freeze contract');
  if (!freeze.includes('## 13.')) err('[freeze-doc] interface-freeze.md must contain §13 remote security freeze contract');
  if (!freeze.includes('assertSecureRemoteExposure') || !freeze.includes('DEFAULT_REMOTE_SCOPES')) {
    err('[freeze-doc] interface-freeze.md missing assertSecureRemoteExposure or DEFAULT_REMOTE_SCOPES contract markers');
  }
  if (!freeze.includes('router.register(spec, handler)') && !freeze.includes('`register(spec, handler)`')) err('[freeze-doc] ControlRouter register(spec, handler) rule missing from interface-freeze.md');
}

console.log(`Architecture audit scanned: ${tasks.length} tasks, ${Object.keys(layerPkgs).length} package dirs, ${subRefsChecked} cross-package subpath refs, ${mockups.length} HTML mockups, ${scannedSrcFiles} implemented TS source files, ${sqlExplainCasesTotal} SQL EXPLAIN cases (001 + 005 + 006).`);
for (const w of warnings) console.log('WARN:', w);
if (errors.length) {
  console.error(`Architecture audit FAILED (${errors.length} issue(s)):`);
  for (const e of errors) console.error('  - ' + e);
  process.exit(1);
}
console.log('Architecture audit OK: 0 issues.');
