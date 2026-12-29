#!/usr/bin/env node
// Hidden acceptance check for android-07-cursor-window. Lives outside fixture workspace; never copy into workspace.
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
  const PROTECTED_SHA = {"package.json":"7232f49741a35c123a2f4b0d4aa5d6a03866779427165ec42f97a9cc88659122"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }

const { sliceCursorPage } = await loadMod();
assert.deepEqual(sliceCursorPage([1, 2, 3, 4, 5], 0, 2), { items: [1, 2], nextCursor: 2 });
assert.deepEqual(sliceCursorPage([1, 2, 3, 4, 5], 2, 2), { items: [3, 4], nextCursor: 4 });
assert.deepEqual(sliceCursorPage([1, 2, 3, 4, 5], 4, 2), { items: [5], nextCursor: null });
assert.deepEqual(sliceCursorPage([1, 2], 10, 5), { items: [], nextCursor: null });
assert.throws(() => sliceCursorPage([1], 0, 0), Error);
  process.stdout.write(JSON.stringify({ ok: true, taskId: "android-07-cursor-window", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
