#!/usr/bin/env node
// Hidden acceptance script for android-05-workmanager-retry. Lives outside task workspace; never edited by agents.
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
  const p = { maxAttempts: 4, baseDelayMs: 1000, maxDelayMs: 5000 };
  assert.deepEqual(mod.planWorkRetry(1, p), { action: 'retry', delayMs: 1000 });
  assert.deepEqual(mod.planWorkRetry(2, p), { action: 'retry', delayMs: 2000 });
  assert.deepEqual(mod.planWorkRetry(3, p), { action: 'retry', delayMs: 4000 });
  assert.deepEqual(mod.planWorkRetry(4, p), { action: 'fail', delayMs: 0 });
  assert.deepEqual(mod.planWorkRetry(5, p), { action: 'fail', delayMs: 0 });
  const capped = mod.planWorkRetry(2, { maxAttempts: 10, baseDelayMs: 3000, maxDelayMs: 5000 });
  assert.deepEqual(capped, { action: 'retry', delayMs: 5000 });
  assert.deepEqual(mod.planWorkRetry(1, { maxAttempts: 1, baseDelayMs: 100, maxDelayMs: 1000 }), { action: 'fail', delayMs: 0 });
  process.stdout.write(JSON.stringify({ ok: true, taskId: 'android-05-workmanager-retry', hiddenCheck: true }) + '\n');
} catch (err) {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
}
