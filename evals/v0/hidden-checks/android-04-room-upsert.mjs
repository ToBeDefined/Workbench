#!/usr/bin/env node
// Hidden acceptance script for android-04-room-upsert. Lives outside task workspace; never edited by agents.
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
  const l0 = [{ id: 'a', value: 1, createdAt: 100, updatedAt: 100 }, { id: 'b', value: 2, createdAt: 200, updatedAt: 200 }];
  const l0Copy = JSON.parse(JSON.stringify(l0));
  const l1 = mod.upsertEntity(l0, { id: 'a', value: 9, createdAt: 555, updatedAt: 300 });
  assert.deepEqual(l0, l0Copy, 'input array not mutated');
  assert.equal(l1.length, 2, 'update must not duplicate row');
  assert.deepEqual(l1[0], { id: 'a', value: 9, createdAt: 100, updatedAt: 300 }, 'createdAt preserved and position preserved');
  const l2 = mod.upsertEntity(l1, { id: 'c', value: 3, updatedAt: 400 });
  assert.deepEqual(l2.map((x) => x.id), ['a', 'b', 'c'], 'new id appended at end');
  assert.equal(l2[2].createdAt, 400);
  const l3 = mod.upsertEntity([l0[0], { id: 'a', value: 99, createdAt: 120, updatedAt: 120 }], { id: 'b', value: 22, updatedAt: 500 });
  assert.equal(l3.length, 2, 'pre-existing duplicate ids collapsed');
  assert.equal(l3[0].value, 1);
  assert.equal(l3[1].value, 22);
  process.stdout.write(JSON.stringify({ ok: true, taskId: 'android-04-room-upsert', hiddenCheck: true }) + '\n');
} catch (err) {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
}
