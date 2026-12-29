#!/usr/bin/env node
/**
 * Headless offline verifier for the Workbench Tern plugin.
 *
 * Modes:
 *   node scripts/verify.mjs --mode smoke [--package <dir>]
 *   node scripts/verify.mjs --mode typecheck [--luau-lsp <bin>]
 *   node scripts/verify.mjs --unit tests/<name>_spec.luau
 *   node scripts/verify.mjs --mode unit --spec tests/<name>_spec.luau
 *   node scripts/verify.mjs --mode scenario --scenario <absScenario.txt>
 */
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

export const PACKAGE_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
export const REPO_ROOT = path.resolve(PACKAGE_ROOT, '..', '..');

export const EXPECTED_UI_MODULES = [
  'src/view-model.luau',
  'views/shared.luau',
  'views/launch.luau',
  'views/attention.luau',
  'views/pool.luau',
  'views/overview.luau',
  'views/detail.luau',
  'views/gates.luau',
  'views/evidence.luau',
  'mr/model-mr.luau',
  'mr/views-mr.luau',
  'mr/actions-mr.luau',
];

export const BAD_OUTPUT_MARKERS = ['plugin failed to load', 'runtime error:', 'WARN tern_plugins'];

const EXCLUDED_COPY_NAMES = new Set(['node_modules', 'dist', '.git', 'shots', 'tern.d.luau', '.workbench-local']);

export function parseArgs(argv) {
  const opts = {
    mode: null,
    spec: null,
    packageDir: PACKAGE_ROOT,
    ternBin: null,
    luauLspBin: null,
    scenario: null,
    help: false,
  };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    const nextVal = () => {
      const v = argv[++i];
      if (v === undefined) throw new Error(`missing value for ${a}`);
      return v;
    };
    if (a === '--mode') opts.mode = nextVal();
    else if (a.startsWith('--mode=')) opts.mode = a.slice('--mode='.length);
    else if (a === '--unit') {
      opts.spec = nextVal();
      if (!opts.mode) opts.mode = 'unit';
    } else if (a.startsWith('--unit=')) {
      opts.spec = a.slice('--unit='.length);
      if (!opts.mode) opts.mode = 'unit';
    } else if (a === '--spec') opts.spec = nextVal();
    else if (a.startsWith('--spec=')) opts.spec = a.slice('--spec='.length);
    else if (a === '--package') opts.packageDir = nextVal();
    else if (a.startsWith('--package=')) opts.packageDir = a.slice('--package='.length);
    else if (a === '--tern') opts.ternBin = nextVal();
    else if (a.startsWith('--tern=')) opts.ternBin = a.slice('--tern='.length);
    else if (a === '--luau-lsp') opts.luauLspBin = nextVal();
    else if (a.startsWith('--luau-lsp=')) opts.luauLspBin = a.slice('--luau-lsp='.length);
    else if (a === '--scenario') opts.scenario = nextVal();
    else if (a.startsWith('--scenario=')) opts.scenario = a.slice('--scenario='.length);
    else if (a === '--help' || a === '-h') opts.help = true;
    else if (!a.startsWith('-') && !opts.spec) {
      if (a.endsWith('.luau') || a.endsWith('.lua')) {
        opts.spec = a;
        if (!opts.mode) opts.mode = 'unit';
      } else if (a.endsWith('.txt')) {
        opts.scenario = a;
      } else {
        throw new Error(`unknown argument: ${a}`);
      }
    } else {
      throw new Error(`unknown argument: ${a}`);
    }
  }
  if (!opts.mode) opts.mode = opts.spec ? 'unit' : opts.scenario ? 'scenario' : 'smoke';
  return opts;
}

function findOnPath(binName) {
  const pathEnv = process.env.PATH || '';
  for (const dir of pathEnv.split(path.delimiter)) {
    if (!dir) continue;
    const candidate = path.join(dir, binName);
    try {
      if (fs.statSync(candidate).isFile()) {
        fs.accessSync(candidate, fs.constants.X_OK);
        return candidate;
      }
    } catch {
      // continue searching
    }
  }
  return null;
}

export function resolveTernBin(explicit) {
  const wanted = explicit || process.env.WB_TERN_BIN || null;
  if (wanted) {
    if (!fs.existsSync(wanted)) throw new Error(`Tern binary not found at '${wanted}'`);
    return path.resolve(wanted);
  }
  const appDefault = '/Applications/Tern.app/Contents/MacOS/tern';
  if (fs.existsSync(appDefault)) return appDefault;
  const onPath = findOnPath(process.platform === 'win32' ? 'tern.exe' : 'tern');
  if (onPath) return onPath;
  throw new Error(`Tern binary not found. Set WB_TERN_BIN or pass --tern <path> (expected ${appDefault} or tern on PATH).`);
}

export function findLuauLsp(explicit) {
  const wanted = explicit || process.env.LUAU_LSP_PATH || process.env.LUAU_LSP || null;
  if (wanted) {
    const abs = path.resolve(wanted);
    if (fs.existsSync(abs) && fs.statSync(abs).isFile()) return abs;
    throw new Error(`luau-lsp specified via flag/env not found or not a file: ${abs}`);
  }
  const candidates = [
    path.join(REPO_ROOT, '.workbench-local/tools/luau-lsp/luau-lsp'),
    path.join(REPO_ROOT, '.workbench-local/tools/luau-lsp/bin/luau-lsp'),
    path.join(REPO_ROOT, '.workbench-local/tools/luau-lsp/current/luau-lsp'),
    path.join(REPO_ROOT, '.workbench-local/bin/luau-lsp'),
  ];
  for (const c of candidates) {
    if (fs.existsSync(c) && fs.statSync(c).isFile()) return c;
  }
  return findOnPath(process.platform === 'win32' ? 'luau-lsp.exe' : 'luau-lsp');
}

export function makeIsolatedTempDir(prefix = 'wb-tern-verify-') {
  const raw = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  return fs.realpathSync(raw);
}

export function buildIsolatedEnv(tmpRoot) {
  const cfgDir = path.join(tmpRoot, 'tern-config');
  const homeDir = path.join(tmpRoot, 'home');
  fs.mkdirSync(cfgDir, { recursive: true, mode: 0o700 });
  fs.mkdirSync(homeDir, { recursive: true, mode: 0o700 });
  const env = { ...process.env, TERN_CONFIG_DIR: cfgDir, HOME: homeDir };
  for (const k of [
    'TERN_PANE',
    'TERN_PANE_SOCKET',
    'TERN_WINDOW_KEY',
    'TERN_WINDOW_SOCKET',
    'TERN_DAEMON_SOCKET',
    'TMUX',
    'STENCIL_LOG',
  ]) {
    delete env[k];
  }
  return env;
}

export function copyPluginPackage(srcDir, destDir) {
  const srcAbs = path.resolve(srcDir);
  const destAbs = path.resolve(destDir);
  if (destAbs === srcAbs || destAbs.startsWith(srcAbs + path.sep)) {
    throw new Error(`refusing to copy plugin package into itself: ${destAbs}`);
  }
  fs.cpSync(srcAbs, destAbs, {
    recursive: true,
    filter: (src) => !EXCLUDED_COPY_NAMES.has(path.basename(src)),
  });
  return destAbs;
}

export function findFilesBySuffix(rootDir, suffix) {
  const out = [];
  const walk = (dir) => {
    if (!fs.existsSync(dir)) return;
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      if (entry.name === 'node_modules' || entry.name === '.git') continue;
      const p = path.join(dir, entry.name);
      if (entry.isDirectory()) walk(p);
      else if (entry.isFile() && entry.name.endsWith(suffix)) out.push(p);
    }
  };
  walk(rootDir);
  return out.sort();
}

export function readManifestModules(pkgDir) {
  const manifestPath = path.join(pkgDir, 'plugin.toml');
  if (!fs.existsSync(manifestPath)) throw new Error(`missing plugin.toml in ${pkgDir}`);
  const text = fs.readFileSync(manifestPath, 'utf8');
  const lines = text.split('\n');
  let section = '';
  let collecting = false;
  let buffer = '';
  for (const line of lines) {
    const secMatch = line.match(/^\s*\[([^\]]+)\]\s*$/);
    if (secMatch && !collecting) {
      section = secMatch[1].trim();
      continue;
    }
    if (section === 'ui.main' && !collecting && /^\s*modules\s*=\s*\[/.test(line)) {
      collecting = true;
      buffer = line.slice(line.indexOf('['));
      if (line.includes(']')) break;
      continue;
    }
    if (collecting) {
      buffer += '\n' + line;
      if (line.includes(']')) break;
    }
  }
  if (!collecting) throw new Error('plugin.toml [ui.main] must declare a modules array');
  const modules = [];
  for (const m of buffer.matchAll(/["']([^"']+\.luau)["']/g)) modules.push(m[1]);
  return modules;
}

export function readMissionBlockTitle(pkgDir) {
  const manifestPath = path.join(pkgDir, 'plugin.toml');
  const text = fs.readFileSync(manifestPath, 'utf8');
  const blocksPart = text.split('[[blocks]]')[1];
  if (blocksPart) {
    const m = blocksPart.match(/^\s*title\s*=\s*"([^"]+)"/m);
    if (m) return m[1];
  }
  return 'Mission Control';
}

export function evaluateTripleCheck(runResult) {
  const combined = `${runResult.stdout || ''}\n${runResult.stderr || ''}`;
  const reasons = [];
  const exitOk = runResult.exitCode === 0 && !runResult.error && !runResult.signal;
  if (!exitOk) {
    reasons.push(`tern plugin test failed exitCode=${runResult.exitCode} signal=${runResult.signal || 'none'} error=${runResult.error || 'none'}`);
  }
  const foundBadMarkers = BAD_OUTPUT_MARKERS.filter((marker) => combined.includes(marker));
  const outputClean = foundBadMarkers.length === 0;
  if (!outputClean) {
    reasons.push(`stderr/stdout contains forbidden markers: ${foundBadMarkers.join(', ')}`);
  }

  const layoutFiles = findFilesBySuffix(runResult.outDir, '.layout.json');
  const parsedLayouts = [];
  const parseErrors = [];
  for (const file of layoutFiles) {
    try {
      parsedLayouts.push({ file, json: JSON.parse(fs.readFileSync(file, 'utf8')) });
    } catch (err) {
      parseErrors.push(`${file}: ${err instanceof Error ? err.message : String(err)}`);
    }
  }
  const layoutsOk = layoutFiles.length > 0 && parseErrors.length === 0;
  if (layoutFiles.length === 0) reasons.push(`no *.layout.json found under ${runResult.outDir}`);
  if (parseErrors.length > 0) reasons.push(`unparseable layout JSON files: ${parseErrors.join('; ')}`);

  return {
    ok: exitOk && outputClean && layoutsOk,
    exitOk,
    outputClean,
    layoutsOk,
    reasons,
    layoutFiles,
    parsedLayouts,
    combined,
  };
}

export function runPluginScenario({ ternBin, packageDir, scenarioLines, scenarioFileName = 'unit.txt', timeoutMs = 120_000 }) {
  const tmpRoot = makeIsolatedTempDir();
  try {
    const tmpPkg = path.join(tmpRoot, 'pkg');
    copyPluginPackage(packageDir, tmpPkg);
    const scDir = path.join(tmpRoot, 'scenarios');
    fs.mkdirSync(scDir, { recursive: true });
    const scenarioPath = path.join(scDir, scenarioFileName);
    fs.writeFileSync(scenarioPath, scenarioLines.join('\n') + '\n');
    const outDir = path.join(tmpRoot, 'out');
    const env = buildIsolatedEnv(tmpRoot);

    const r = spawnSync(ternBin, ['plugin', 'test', tmpPkg, scenarioPath, '--out', outDir], {
      encoding: 'utf8',
      env,
      shell: false,
      timeout: timeoutMs,
      maxBuffer: 64 * 1024 * 1024,
    });
    const runResult = {
      exitCode: typeof r.status === 'number' ? r.status : 1,
      signal: r.signal || null,
      error: r.error ? String(r.error.message || r.error) : null,
      stdout: r.stdout || '',
      stderr: r.stderr || '',
      outDir,
      tmpPkg,
    };
    const check = evaluateTripleCheck(runResult);
    return { ...check, runResult };
  } finally {
    if (process.env.WB_PLUGIN_VERIFY_KEEP_TMP === '1') {
      process.stderr.write(`[verify] keeping temp dir: ${tmpRoot}\n`);
    } else {
      fs.rmSync(tmpRoot, { recursive: true, force: true });
    }
  }
}

export function runSmoke(opts) {
  const pkgDir = path.resolve(opts.packageDir);
  const ternBin = resolveTernBin(opts.ternBin);
  const modules = readManifestModules(pkgDir);
  const reasons = [];
  const stems = new Set();
  for (const rel of modules) {
    const abs = path.join(pkgDir, rel);
    if (!fs.existsSync(abs)) reasons.push(`manifest module file does not exist: ${rel}`);
    const stem = path.basename(rel).replace(/\.luau?$/, '');
    if (stems.has(stem)) reasons.push(`duplicate module stem in manifest: ${stem}`);
    stems.add(stem);
  }
  for (const expected of EXPECTED_UI_MODULES) {
    if (!modules.includes(expected)) reasons.push(`manifest [ui.main].modules missing required module: ${expected}`);
  }

  let scenarioLines;
  if (opts.scenario) {
    const scAbs = path.resolve(opts.scenario);
    if (!fs.existsSync(scAbs)) throw new Error(`scenario file not found: ${scAbs}`);
    scenarioLines = fs.readFileSync(scAbs, 'utf8').split('\n');
  } else {
    scenarioLines = ['palette "Workbench: Open Mission Control"', 'wait 200', 'key Enter', 'wait 500', 'shot smoke'];
  }

  const result = runPluginScenario({
    ternBin,
    packageDir: pkgDir,
    scenarioLines,
    scenarioFileName: 'smoke.txt',
  });

  if (!opts.scenario && result.ok) {
    const hasMountedRoot = result.parsedLayouts.some(({ json }) => {
      if (!json || !Array.isArray(json.elements)) return false;
      return json.elements.some(
        (el) =>
          el &&
          typeof el.path === 'string' &&
          el.path.includes('div.plugin-mount') &&
          el.path.includes('wb-mission-root') &&
          el.visible === true &&
          Array.isArray(el.rect) &&
          Number(el.rect[2]) > 0
      );
    });
    if (!hasMountedRoot) {
      reasons.push('ui.luau bundle did not mount visibly (wb-mission-root missing from layout.json) — a stem require may have failed');
    }
  }

  const allReasons = [...reasons, ...result.reasons];
  if (allReasons.length > 0) {
    process.stderr.write(`smoke FAILED for ${pkgDir}:\n`);
    for (const r of allReasons) process.stderr.write(`  - ${r}\n`);
    if (result.runResult.stderr) process.stderr.write(`--- tern stderr ---\n${result.runResult.stderr}\n`);
    if (result.runResult.stdout) process.stderr.write(`--- tern stdout tail ---\n${result.runResult.stdout.slice(-2000)}\n`);
    return 1;
  }

  process.stdout.write(`smoke OK: ${result.layoutFiles.length} layout files parsed; wb-mission-root mounted; stderr clean\n`);
  return 0;
}

function buildUnitHostLuau(specStem) {
  return [
    `-- generated temporary unit-test host by verify.mjs (never written to source package)`,
    `local spec = require("./tests/${specStem}")`,
    `if type(spec) == "function" then`,
    `\tspec()`,
    `end`,
    `tern.block.define("mission", {`,
    `\tinit = function()`,
    `\t\treturn { ok = true }`,
    `\tend,`,
    `\tmodel = function()`,
    `\t\treturn { ok = true }`,
    `\tend,`,
    `})`,
    '',
  ].join('\n');
}

export function runUnit(opts) {
  if (!opts.spec) {
    process.stderr.write('unit mode requires --unit <spec.luau> or --spec <spec.luau>\n');
    return 2;
  }
  const pkgDir = path.resolve(opts.packageDir);
  const candidates = [path.resolve(opts.spec), path.resolve(pkgDir, opts.spec)];
  const specAbs = candidates.find((p) => fs.existsSync(p) && fs.statSync(p).isFile());
  if (!specAbs) {
    process.stderr.write(`unit spec file not found: tried ${candidates.join(', ')}\n`);
    return 2;
  }

  const ternBin = resolveTernBin(opts.ternBin);
  const tmpRoot = makeIsolatedTempDir('wb-tern-unit-');
  try {
    const tmpPkg = path.join(tmpRoot, 'pkg');
    copyPluginPackage(pkgDir, tmpPkg);

    const baseName = path.basename(specAbs);
    const rawStem = baseName.replace(/\.luau?$/, '');
    const stem = /^[A-Za-z0-9_-]+$/.test(rawStem) ? rawStem : 'wb_unit_spec';
    const targetName = stem === rawStem ? baseName : `${stem}.luau`;
    const testsDir = path.join(tmpPkg, 'tests');
    fs.mkdirSync(testsDir, { recursive: true });
    fs.copyFileSync(specAbs, path.join(testsDir, targetName));

    fs.writeFileSync(path.join(tmpPkg, 'host.luau'), buildUnitHostLuau(stem));

    const scDir = path.join(tmpRoot, 'scenarios');
    fs.mkdirSync(scDir, { recursive: true });
    const scenarioPath = path.join(scDir, 'unit.txt');
    fs.writeFileSync(scenarioPath, 'shot unit\n');
    const outDir = path.join(tmpRoot, 'out');
    const env = buildIsolatedEnv(tmpRoot);

    const r = spawnSync(ternBin, ['plugin', 'test', tmpPkg, scenarioPath, '--out', outDir], {
      encoding: 'utf8',
      env,
      shell: false,
      timeout: 120_000,
      maxBuffer: 64 * 1024 * 1024,
    });

    const check = evaluateTripleCheck({
      exitCode: typeof r.status === 'number' ? r.status : 1,
      signal: r.signal || null,
      error: r.error ? String(r.error.message || r.error) : null,
      stdout: r.stdout || '',
      stderr: r.stderr || '',
      outDir,
    });

    if (!check.ok) {
      process.stderr.write(`unit FAILED for ${specAbs}:\n`);
      for (const reason of check.reasons) process.stderr.write(`  - ${reason}\n`);
      if (r.stderr) process.stderr.write(r.stderr);
      if (r.stdout) process.stderr.write(`--- tern stdout tail ---\n${r.stdout.slice(-2000)}\n`);
      return 1;
    }

    process.stdout.write(`unit OK: ${baseName} (${check.layoutFiles.length} layout files)\n`);
    return 0;
  } finally {
    if (process.env.WB_PLUGIN_VERIFY_KEEP_TMP === '1') {
      process.stderr.write(`[verify] keeping temp dir: ${tmpRoot}\n`);
    } else {
      fs.rmSync(tmpRoot, { recursive: true, force: true });
    }
  }
}

function walkRealLuauFiles(rootDir) {
  const out = [];
  const walk = (dir) => {
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      if (entry.name === 'node_modules' || entry.name === '.git') continue;
      const full = path.join(dir, entry.name);
      if (entry.isDirectory()) walk(full);
      else if (entry.isFile() && entry.name.endsWith('.luau')) out.push(full);
    }
  };
  walk(rootDir);
  return out.sort();
}

export function runTypecheck(opts) {
  let luauLspBin;
  try {
    luauLspBin = findLuauLsp(opts.luauLspBin);
  } catch (err) {
    process.stderr.write(`${err instanceof Error ? err.message : String(err)}\n`);
    luauLspBin = null;
  }
  if (!luauLspBin) {
    process.stderr.write(
      [
        'luau-lsp not found; typecheck cannot run (refusing to skip silently).',
        `Install into project tool cache: ${path.join(REPO_ROOT, '.workbench-local/tools/luau-lsp/luau-lsp')}`,
        '  macOS download: https://github.com/JohnnyMorganz/luau-lsp/releases (asset luau-lsp-macos.zip, verify sha256, unzip, chmod +x luau-lsp)',
        'Or install luau-lsp on PATH, set LUAU_LSP_PATH, or pass --luau-lsp <absPath>.',
        '',
      ].join('\n')
    );
    return 2;
  }

  let ternBin;
  try {
    ternBin = resolveTernBin(opts.ternBin);
  } catch (err) {
    process.stderr.write(`${err instanceof Error ? err.message : String(err)}\n`);
    return 2;
  }

  const pkgDir = path.resolve(opts.packageDir);
  const tmpRoot = makeIsolatedTempDir('wb-tern-typecheck-');
  try {
    const typesDir = path.join(tmpRoot, 'types');
    fs.mkdirSync(typesDir, { recursive: true });
    const env = buildIsolatedEnv(tmpRoot);
    const tRes = spawnSync(ternBin, ['plugin', 'types', typesDir], {
      encoding: 'utf8',
      env,
      shell: false,
      timeout: 30_000,
    });
    const ternDLuau = path.join(typesDir, 'tern.d.luau');
    if (tRes.status !== 0 || !fs.existsSync(ternDLuau) || fs.statSync(ternDLuau).size === 0) {
      process.stderr.write(`tern plugin types failed (exit=${tRes.status}):\n${tRes.stdout || ''}\n${tRes.stderr || ''}\n`);
      return 1;
    }

    const mirrorDir = path.join(tmpRoot, 'mirror');
    copyPluginPackage(pkgDir, mirrorDir);
    fs.writeFileSync(path.join(mirrorDir, '.luaurc'), JSON.stringify({ languageMode: 'nonstrict' }) + '\n');

    const realFiles = walkRealLuauFiles(mirrorDir);
    const relFiles = realFiles.map((f) => path.relative(mirrorDir, f)).sort();
    if (relFiles.length === 0) {
      process.stderr.write(`no .luau source files found under ${pkgDir}\n`);
      return 1;
    }

    let modules = [];
    try {
      modules = readManifestModules(mirrorDir);
    } catch (err) {
      process.stderr.write(`${err instanceof Error ? err.message : String(err)}\n`);
      return 1;
    }
    const moduleTargets = new Map();
    for (const rel of modules) {
      const target = path.join(mirrorDir, rel);
      if (!fs.existsSync(target)) {
        process.stderr.write(`manifest module missing on disk: ${rel}\n`);
        return 1;
      }
      const stem = path.basename(rel).replace(/\.luau?$/, '');
      moduleTargets.set(stem, target);
    }

    // In Tern's ui bundle, require('<stem>') resolves by manifest module stem. luau-lsp follows Luau's
    // file-relative string require rules, so in this temporary mirror we place <stem>.luau symlinks
    // alongside candidate directories to point luau-lsp at the exact whitelisted module files.
    const dirsForLinks = new Set([mirrorDir]);
    for (const f of realFiles) {
      let cur = path.dirname(f);
      while (cur.startsWith(mirrorDir)) {
        dirsForLinks.add(cur);
        if (cur === mirrorDir) break;
        cur = path.dirname(cur);
      }
    }
    for (const dir of dirsForLinks) {
      for (const [stem, target] of moduleTargets) {
        const linkPath = path.join(dir, `${stem}.luau`);
        if (path.resolve(linkPath) === path.resolve(target)) continue;
        if (fs.existsSync(linkPath)) continue;
        fs.symlinkSync(target, linkPath);
      }
    }

    const args = ['analyze', '--platform=standard', `--definitions=${ternDLuau}`, ...relFiles];
    const r = spawnSync(luauLspBin, args, {
      cwd: mirrorDir,
      encoding: 'utf8',
      env,
      shell: false,
      timeout: 120_000,
      maxBuffer: 32 * 1024 * 1024,
    });

    const combined = `${r.stdout || ''}\n${r.stderr || ''}`;
    const hasErrorDiagnostic = /TypeError:|SyntaxError:/.test(combined);
    if (r.status !== 0 || r.error || hasErrorDiagnostic) {
      process.stderr.write(`luau-lsp typecheck FAILED (exit=${r.status}, error=${r.error ? String(r.error.message || r.error) : 'none'}):\n`);
      if (r.stderr) process.stderr.write(r.stderr);
      if (r.stdout) process.stderr.write(r.stdout);
      return 1;
    }

    process.stdout.write(`typecheck OK: ${relFiles.length} Luau files checked (${path.basename(luauLspBin)})\n`);
    return 0;
  } finally {
    if (process.env.WB_PLUGIN_VERIFY_KEEP_TMP === '1') {
      process.stderr.write(`[verify] keeping temp dir: ${tmpRoot}\n`);
    } else {
      fs.rmSync(tmpRoot, { recursive: true, force: true });
    }
  }
}

export function runScenarioMode(opts) {
  if (!opts.scenario) {
    process.stderr.write('scenario mode requires --scenario <absScenario.txt>\n');
    return 2;
  }
  const scAbs = path.resolve(opts.scenario);
  if (!fs.existsSync(scAbs)) {
    process.stderr.write(`scenario file not found: ${scAbs}\n`);
    return 2;
  }
  const ternBin = resolveTernBin(opts.ternBin);
  const lines = fs.readFileSync(scAbs, 'utf8').split('\n');
  const result = runPluginScenario({
    ternBin,
    packageDir: path.resolve(opts.packageDir),
    scenarioLines: lines,
    scenarioFileName: path.basename(scAbs),
  });
  if (!result.ok) {
    process.stderr.write(`scenario FAILED:\n`);
    for (const r of result.reasons) process.stderr.write(`  - ${r}\n`);
    if (result.runResult.stderr) process.stderr.write(result.runResult.stderr);
    if (result.runResult.stdout) process.stderr.write(result.runResult.stdout.slice(-2000));
    return 1;
  }
  process.stdout.write(`scenario OK: ${result.layoutFiles.length} layout files\n`);
  return 0;
}

const HELP_TEXT = `Usage: node clients/tern-plugin/scripts/verify.mjs [options]

Options:
  --mode <smoke|typecheck|unit|scenario>
  --unit <spec.luau>           Run Luau unit spec via temporary host in os.tmpdir()
  --spec <spec.luau>           Alias for unit spec path
  --scenario <file.txt>        Scenario file for smoke or scenario mode
  --package <dir>              Plugin package source directory (default: clients/tern-plugin)
  --tern <path>                Tern executable path (or WB_TERN_BIN)
  --luau-lsp <path>            luau-lsp executable path (or LUAU_LSP_PATH / project cache / PATH)
  -h, --help                   Show this help
`;

export function main(argv = process.argv.slice(2)) {
  const opts = parseArgs(argv);
  if (opts.help) {
    process.stdout.write(HELP_TEXT);
    return 0;
  }
  switch (opts.mode) {
    case 'smoke':
      return runSmoke(opts);
    case 'typecheck':
      return runTypecheck(opts);
    case 'unit':
      return runUnit(opts);
    case 'scenario':
      return runScenarioMode(opts);
    default:
      process.stderr.write(`unknown mode '${opts.mode}'\n${HELP_TEXT}`);
      return 2;
  }
}

const invokedDirectly = (() => {
  const entry = process.argv[1];
  if (!entry) return false;
  return path.resolve(entry) === fileURLToPath(import.meta.url);
})();

if (invokedDirectly) {
  try {
    process.exitCode = main();
  } catch (err) {
    process.stderr.write(`verify.mjs error: ${err instanceof Error ? err.stack || err.message : String(err)}\n`);
    process.exitCode = 1;
  }
}
