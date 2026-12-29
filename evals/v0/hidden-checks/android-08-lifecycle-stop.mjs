#!/usr/bin/env node
// Hidden acceptance script for android-08-lifecycle-stop. Lives outside task workspace; never edited by agents.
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
  const g = mod.createLifecycleGate();
  assert.equal(g.getState(), 'INITIALIZED');
  assert.equal(g.shouldDeliver(), false);
  assert.equal(g.dispatch('ON_CREATE'), 'CREATED');
  assert.equal(g.shouldDeliver(), false);
  g.dispatch('ON_START');
  assert.equal(g.isActive(), true);
  g.dispatch('ON_RESUME');
  assert.equal(g.isActive(), true);
  assert.equal(g.dispatch('ON_PAUSE'), 'STARTED');
  assert.equal(g.shouldDeliver(), true, 'ON_PAUSE still STARTED state remains active');
  assert.equal(g.dispatch('ON_STOP'), 'STOPPED');
  assert.equal(g.isActive(), false, 'STOPPED must not be active');
  assert.equal(g.shouldDeliver(), false, 'sensor delivery must stop after ON_STOP');
  g.dispatch('ON_START');
  g.dispatch('ON_DESTROY');
  assert.equal(g.isActive(), false);
  assert.throws(() => g.dispatch('ON_RESUME'), Error, 'cannot resume after DESTROYED');
  assert.throws(() => g.dispatch('BOGUS'), Error);
  process.stdout.write(JSON.stringify({ ok: true, taskId: 'android-08-lifecycle-stop', hiddenCheck: true }) + '\n');
} catch (err) {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
}
