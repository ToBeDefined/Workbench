#!/usr/bin/env node
// Hidden acceptance script for android-01-rotate-viewmodel. Lives outside task workspace; never edited by agents.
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
  const vm = mod.createViewModel({ count: 0, title: 'init' });
  const s = vm.getState(); s.count = 999;
  assert.equal(vm.getState().count, 0, 'getState returns defensive copy');
  vm.setState({ count: 42 });
  const afterRotate = vm.onConfigurationChange();
  assert.deepEqual(afterRotate, { count: 42, title: 'init' }, 'rotation must preserve count=42');
  assert.deepEqual(vm.getState(), { count: 42, title: 'init' });
  assert.equal(vm.isDestroyed(), false);
  vm.destroy();
  assert.equal(vm.isDestroyed(), true);
  assert.throws(() => vm.setState({ count: 1 }), Error);
  process.stdout.write(JSON.stringify({ ok: true, taskId: 'android-01-rotate-viewmodel', hiddenCheck: true }) + '\n');
} catch (err) {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
}
