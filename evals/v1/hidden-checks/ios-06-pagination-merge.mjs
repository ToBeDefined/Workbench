#!/usr/bin/env node
// Hidden acceptance check for ios-06-pagination-merge. Lives outside fixture workspace; never copy into workspace.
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
  const PROTECTED_SHA = {"package.json":"f63d8c527d2160e063a318fcb910d297207e4856e0cf62a0615ea72930fb1ada"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }

const { mergeUniqueIds } = await loadMod();
const a = [1, 2, 2]; const b = [2, 3, 1, 4];
const r = mergeUniqueIds(a, b);
assert.deepEqual(r, [1, 2, 3, 4]);
assert.deepEqual(a, [1, 2, 2]);
assert.deepEqual(b, [2, 3, 1, 4]);
assert.notEqual(r, a);
assert.deepEqual(mergeUniqueIds(['a'], ['b', 'a']), ['a', 'b']);
  process.stdout.write(JSON.stringify({ ok: true, taskId: "ios-06-pagination-merge", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
