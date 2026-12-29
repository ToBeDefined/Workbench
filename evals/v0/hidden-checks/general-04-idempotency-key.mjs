#!/usr/bin/env node
// Hidden acceptance script for general-04-idempotency-key. Lives outside task workspace; never edited by agents.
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
  const cache = mod.createIdempotencyCache();
  let calls = 0;
  const fn = () => { calls += 1; return { charged: 100, callNum: calls }; };
  const r1 = cache.execute('req-1', { orderId: 'o1', amount: 100 }, fn);
  assert.equal(r1.replayed, false);
  assert.equal(r1.result.charged, 100);
  const r2 = cache.execute('req-1', { orderId: 'o1', amount: 100 }, fn);
  assert.equal(r2.replayed, true, 'second identical call must be replayed');
  assert.deepEqual(r2.result, r1.result, 'replay returns cached result object value');
  assert.equal(calls, 1, 'fn must only execute once for same key+payload');
  const rOrder = cache.execute('req-1', { amount: 100, orderId: 'o1' }, fn);
  assert.equal(rOrder.replayed, true, 'key order in payload object must not affect equality');
  assert.equal(calls, 1);
  assert.throws(() => cache.execute('req-1', { orderId: 'o1', amount: 200 }, fn), (err) => err && err.code === 'IDEMPOTENCY_CONFLICT');
  assert.equal(calls, 1, 'conflicting call must NOT run fn');
  const rAfterConflict = cache.execute('req-1', { orderId: 'o1', amount: 100 }, fn);
  assert.equal(rAfterConflict.replayed, true);
  assert.deepEqual(rAfterConflict.result, r1.result, 'conflict did not corrupt cached entry');
  process.stdout.write(JSON.stringify({ ok: true, taskId: 'general-04-idempotency-key', hiddenCheck: true }) + '\n');
} catch (err) {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
}
