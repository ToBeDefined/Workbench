#!/usr/bin/env node
// Hidden acceptance script for ios-06-search-race. Lives outside task workspace; never edited by agents.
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
  const pending = new Map();
  let fetchCalls = 0;
  const fetchFn = (q) => { fetchCalls += 1; return new Promise((resolve) => { pending.set(q, resolve); }); };
  const c = mod.createSearchController(fetchFn);
  const pOld = c.search('swift');
  const pNew = c.search('swiftui');
  pending.get('swiftui')(['swiftui-1']);
  const rNew = await pNew;
  assert.equal(rNew.stale, false);
  assert.deepEqual(c.currentResults(), ['swiftui-1']);
  pending.get('swift')(['swift-stale-1']);
  const rOld = await pOld;
  assert.equal(rOld.stale, true, 'older response must be marked stale');
  assert.deepEqual(c.currentResults(), ['swiftui-1'], 'stale response must NOT overwrite newer results');
  const beforeCalls = fetchCalls;
  const rEmpty = await c.search('');
  assert.equal(fetchCalls, beforeCalls, 'empty query must not invoke fetchFn');
  assert.deepEqual(rEmpty, { query: '', stale: false, results: [] });
  assert.deepEqual(c.currentResults(), []);
  process.stdout.write(JSON.stringify({ ok: true, taskId: 'ios-06-search-race', hiddenCheck: true }) + '\n');
} catch (err) {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
}
