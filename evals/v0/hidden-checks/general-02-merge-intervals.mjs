#!/usr/bin/env node
// Hidden acceptance script for general-02-merge-intervals. Lives outside task workspace; never edited by agents.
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
  const input = [[10, 15], [1, 3], [3, 5], [20, 25], [4, 12]];
  const snapshot = JSON.stringify(input);
  const m = mod.mergeIntervals(input);
  assert.equal(JSON.stringify(input), snapshot, 'input must not be sorted/mutated in place');
  assert.deepEqual(m, [[1, 15], [20, 25]], 'touching [1,3]+[3,5] and overlapping [4,12] merge into [1,15]');
  assert.notEqual(m[0], input[2]);
  assert.deepEqual(mod.mergeIntervals([]), []);
  assert.deepEqual(mod.mergeIntervals([[5, 5], [5, 7]]), [[5, 7]]);
  assert.throws(() => mod.mergeIntervals([[5, 2]]), RangeError);
  assert.throws(() => mod.mergeIntervals([[NaN, 2]]), RangeError);
  assert.throws(() => mod.mergeIntervals([[1]]), RangeError);
  process.stdout.write(JSON.stringify({ ok: true, taskId: 'general-02-merge-intervals', hiddenCheck: true }) + '\n');
} catch (err) {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
}
