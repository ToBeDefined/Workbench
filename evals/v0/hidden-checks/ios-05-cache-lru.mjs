#!/usr/bin/env node
// Hidden acceptance script for ios-05-cache-lru. Lives outside task workspace; never edited by agents.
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
  assert.throws(() => mod.createLruCache(0), RangeError);
  assert.throws(() => mod.createLruCache(-2), RangeError);
  assert.throws(() => mod.createLruCache(1.5), RangeError);
  const c = mod.createLruCache(2);
  c.put('a', 1); c.put('b', 2);
  assert.deepEqual(c.keys(), ['a', 'b']);
  assert.equal(c.get('a'), 1, 'get returns stored value');
  c.put('c', 3);
  assert.equal(c.get('b'), undefined, 'b was LRU after get(a), so b must be evicted');
  assert.deepEqual(c.keys(), ['a', 'c'], 'keys order after evicting b and before reading a');
  assert.equal(c.get('a'), 1);
  const c2 = mod.createLruCache(2);
  c2.put('x', 10); c2.put('y', 20);
  c2.put('x', 11);
  assert.deepEqual(c2.keys(), ['y', 'x'], 'updating x promotes x after y');
  assert.equal(c2.get('y'), 20);
  assert.deepEqual(c2.keys(), ['x', 'y'], 'get(y) promotes y to MRU');
  assert.equal(c2.size(), 2);
  process.stdout.write(JSON.stringify({ ok: true, taskId: 'ios-05-cache-lru', hiddenCheck: true }) + '\n');
} catch (err) {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
}
