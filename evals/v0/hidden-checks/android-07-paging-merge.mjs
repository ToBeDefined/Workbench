#!/usr/bin/env node
// Hidden acceptance script for android-07-paging-merge. Lives outside task workspace; never edited by agents.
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
  const s0 = { items: [{ id: 'b' }], nextKey: 'n1', prevKey: 'p1' };
  const s1 = mod.reducePagingState(s0, { type: 'append', page: { items: [{ id: 'b' }, { id: 'c' }, { id: 'c' }], nextKey: 'n2' } });
  assert.deepEqual(s1.items.map((x) => x.id), ['b', 'c'], 'append keeps existing items and dedupes new ids');
  assert.equal(s1.nextKey, 'n2');
  assert.equal(s1.prevKey, 'p1');
  const s2 = mod.reducePagingState(s1, { type: 'prepend', page: { items: [{ id: 'a' }, { id: 'c' }], prevKey: 'p0' } });
  assert.deepEqual(s2.items.map((x) => x.id), ['a', 'b', 'c'], 'prepend puts new ids before existing and dedupes overlap');
  assert.equal(s2.nextKey, 'n2', 'prepend keeps nextKey unchanged');
  assert.equal(s2.prevKey, 'p0');
  const s3 = mod.reducePagingState(s2, { type: 'refresh', page: { items: [{ id: 'z' }, { id: 'z' }], nextKey: 'rz', prevKey: null } });
  assert.deepEqual(s3, { items: [{ id: 'z' }], nextKey: 'rz', prevKey: null });
  assert.deepEqual(s0, { items: [{ id: 'b' }], nextKey: 'n1', prevKey: 'p1' }, 'original state untouched');
  assert.throws(() => mod.reducePagingState(s0, { type: 'bogus' }), Error);
  process.stdout.write(JSON.stringify({ ok: true, taskId: 'android-07-paging-merge', hiddenCheck: true }) + '\n');
} catch (err) {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
}
