#!/usr/bin/env node
// Hidden acceptance script for android-02-prefs-migrate. Lives outside task workspace; never edited by agents.
import assert from 'node:assert/strict';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const wsIdx = process.argv.indexOf('--workspace');
if (wsIdx < 0 || !process.argv[wsIdx + 1]) {
  process.stderr.write('Usage: node hidden-check.mjs --workspace <candidateWorkspaceDir>\n');
  process.exit(2);
}
const ws = path.resolve(process.argv[wsIdx + 1]);
const mod = await import(pathToFileURL(path.join(ws, 'src', 'index.js')).href);

try {
  const raw = { dark_mode_int: '1', volume_str: '80', userName: 'sam' };
  const rawCopy = JSON.parse(JSON.stringify(raw));
  const m = mod.migratePrefs(raw);
  assert.deepEqual(raw, rawCopy, 'input must not be mutated');
  assert.equal(m.dark_mode, true);
  assert.equal(typeof m.dark_mode, 'boolean');
  assert.equal(m.volume, 80);
  assert.equal(typeof m.volume, 'number');
  assert.equal(m.userName, 'sam');
  assert.equal('dark_mode_int' in m, false, 'legacy key removed');
  assert.equal('volume_str' in m, false, 'legacy key removed');
  const m0 = mod.migratePrefs({ dark_mode_int: 0, volume_str: 'bad' });
  assert.equal(m0.dark_mode, false);
  assert.equal(m0.volume, 50);
  const existing = mod.migratePrefs({ dark_mode: true, volume: 33, dark_mode_int: 0, volume_str: '99' });
  assert.equal(existing.dark_mode, true);
  assert.equal(existing.volume, 33);
  assert.deepEqual(mod.migratePrefs(m), m, 'migration is idempotent');
  assert.deepEqual(mod.migratePrefs({}), { dark_mode: false, volume: 50 });
  process.stdout.write(JSON.stringify({ ok: true, taskId: 'android-02-prefs-migrate', hiddenCheck: true }) + '\n');
} catch (err) {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
}
