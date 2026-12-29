#!/usr/bin/env node
// Hidden acceptance script for ios-01-toggle-persist. Lives outside task workspace; never edited by agents.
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
  const storage = { toggle: false };
  const s1 = mod.createToggleStore(storage);
  assert.equal(s1.isOn(), false);
  s1.setOn(true);
  assert.equal(s1.isOn(), true);
  assert.equal(storage.toggle, true, 'setOn(true) must persist into storage');
  const s2 = mod.createToggleStore(storage);
  assert.equal(s2.isOn(), true, 'relaunched store must read persisted ON state');
  s2.setOn(false);
  assert.equal(storage.toggle, false);
  const s3 = mod.createToggleStore(storage);
  assert.equal(s3.isOn(), false, 'relaunched store must read persisted OFF state');
  const s4 = mod.createToggleStore({});
  assert.equal(s4.isOn(), false, 'default storage value is false');
  s4.setOn(1);
  assert.equal(s4.storage.toggle, true, 'setOn coerces truthy values to boolean');
  process.stdout.write(JSON.stringify({ ok: true, taskId: 'ios-01-toggle-persist', hiddenCheck: true }) + '\n');
} catch (err) {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
}
