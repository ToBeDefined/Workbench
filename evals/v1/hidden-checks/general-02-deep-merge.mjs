#!/usr/bin/env node
// Hidden acceptance check for general-02-deep-merge. Lives outside fixture workspace; never copy into workspace.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { pathToFileURL } from 'node:url';

const wsIdx = process.argv.indexOf('--workspace');
if (wsIdx < 0 || !process.argv[wsIdx + 1]) {
  process.stderr.write('Usage: node hidden-check.mjs --workspace <candidateDir>\n');
  process.exit(2);
}
const ws = path.resolve(process.argv[wsIdx + 1]);
const sha256File = (p) => crypto.createHash('sha256').update(fs.readFileSync(p)).digest('hex');
const SRC_REL = "src/index.js";
const loadMod = async () => import(pathToFileURL(path.join(ws, SRC_REL)).href);

async function run() {
  const PROTECTED_SHA = {"package.json":"361457162aa3eb2c2991bc5a6915bf59780e64dc87270ff7893b560bea7f0b6d"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }

const { deepMerge } = await loadMod();
const t = { a: 1, nested: { x: 1, y: 2 }, arr: [1, 2] };
const s = { nested: { y: 3, z: 4 }, arr: [9], b: 5 };
const r = deepMerge(t, s);
assert.deepEqual(r, { a: 1, nested: { x: 1, y: 3, z: 4 }, arr: [9], b: 5 });
r.nested.x = 999; r.arr.push(777);
assert.deepEqual(t, { a: 1, nested: { x: 1, y: 2 }, arr: [1, 2] });
assert.deepEqual(s.arr, [9]);
  process.stdout.write(JSON.stringify({ ok: true, taskId: "general-02-deep-merge", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
