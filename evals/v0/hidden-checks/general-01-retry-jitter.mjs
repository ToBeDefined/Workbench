#!/usr/bin/env node
// Hidden acceptance script for general-01-retry-jitter. Lives outside task workspace; never edited by agents.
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
  assert.throws(() => mod.computeBackoffDelay(0, { baseMs: 100, capMs: 5000 }), RangeError);
  assert.throws(() => mod.computeBackoffDelay(1.5, { baseMs: 100, capMs: 5000 }), RangeError);
  const o = { baseMs: 100, capMs: 5000, rand: () => 0 };
  assert.deepEqual(mod.computeBackoffDelay(1, o), { delayMs: 0, capMs: 100 });
  assert.deepEqual(mod.computeBackoffDelay(2, o), { delayMs: 0, capMs: 200 });
  assert.deepEqual(mod.computeBackoffDelay(3, { baseMs: 100, capMs: 5000, rand: () => 0.5 }), { delayMs: 200, capMs: 400 });
  assert.deepEqual(mod.computeBackoffDelay(20, { baseMs: 100, capMs: 5000, rand: () => 0.5 }), { delayMs: 2500, capMs: 5000 });
  const huge = mod.computeBackoffDelay(1000, { baseMs: 100, capMs: 5000, rand: () => 0.25 });
  assert.deepEqual(huge, { delayMs: 1250, capMs: 5000 });
  assert.equal(Number.isFinite(huge.delayMs), true);
  process.stdout.write(JSON.stringify({ ok: true, taskId: 'general-01-retry-jitter', hiddenCheck: true }) + '\n');
} catch (err) {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
}
