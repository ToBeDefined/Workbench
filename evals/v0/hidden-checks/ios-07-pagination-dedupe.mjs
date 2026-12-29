#!/usr/bin/env node
// Hidden acceptance script for ios-07-pagination-dedupe. Lives outside task workspace; never edited by agents.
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
  const p1 = { items: [{ id: 'a' }, { id: 'b' }], nextCursor: 'c1' };
  const p2 = { items: [{ id: 'b' }, { id: 'c' }], nextCursor: 'c2' };
  const p3 = { items: [{ id: 'c' }, { id: 'd' }], nextCursor: null };
  const r = mod.mergeCursorPages([p1, p2, p3]);
  assert.deepEqual(r.items.map((x) => x.id), ['a', 'b', 'c', 'd']);
  assert.equal(r.stoppedEarly, false);
  const loop = mod.mergeCursorPages([p1, { items: [{ id: 'z' }], nextCursor: 'c1' }, { items: [{ id: 'never' }], nextCursor: 'c9' }]);
  assert.deepEqual(loop.items.map((x) => x.id), ['a', 'b', 'z'], 'stops after repeated cursor page and excludes later pages');
  assert.equal(loop.stoppedEarly, true);
  const extraAfterNull = mod.mergeCursorPages([p3, { items: [{ id: 'ghost' }], nextCursor: null }]);
  assert.equal(extraAfterNull.stoppedEarly, true);
  assert.deepEqual(extraAfterNull.items.map((x) => x.id), ['c', 'd'], 'pages after null cursor are excluded');
  assert.deepEqual(mod.mergeCursorPages([]), { items: [], stoppedEarly: false });
  process.stdout.write(JSON.stringify({ ok: true, taskId: 'ios-07-pagination-dedupe', hiddenCheck: true }) + '\n');
} catch (err) {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
}
