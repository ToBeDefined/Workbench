#!/usr/bin/env node
// Hidden acceptance script for ios-02-counter-restore. Lives outside task workspace; never edited by agents.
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
  assert.equal(mod.restoreCounter('7'), 7);
  assert.equal(typeof mod.restoreCounter('7'), 'number');
  assert.equal(mod.restoreCounter(-5), 0);
  assert.equal(mod.restoreCounter('abc'), 0);
  assert.equal(mod.restoreCounter(Number.NaN), 0);
  assert.equal(mod.restoreCounter(Infinity), 0);
  assert.equal(mod.restoreCounter(3.9), 3);
  assert.equal(mod.restoreCounter(500), 100);
  assert.equal(mod.restoreCounter(500, 20), 20);
  assert.deepEqual(mod.incrementCounter(4), { value: 5, capped: false });
  assert.deepEqual(mod.incrementCounter(100, 100), { value: 100, capped: true });
  assert.deepEqual(mod.incrementCounter(99, 100), { value: 100, capped: false });
  process.stdout.write(JSON.stringify({ ok: true, taskId: 'ios-02-counter-restore', hiddenCheck: true }) + '\n');
} catch (err) {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
}
