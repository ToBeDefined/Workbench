#!/usr/bin/env node
// Hidden acceptance check for recovery-03-crash-heap-index. Lives outside fixture workspace; never copy into workspace.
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
  const PROTECTED_SHA = {"package.json":"081941140ee66466c2a3f6e97283bdfb2dbe4b4b8310e6ba8f0d7da3f16c25e8",".wb-journal/crash.log":"66093e79c9cebb1bbb66abe707cc81fbd08187f9c96ef0911571fb2661e85f43"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }
const mod = await loadMod();
const h = mod.createMinHeap();
assert.equal(h.pop(), undefined);
for (const v of [9, 4, 7, 1, 8, 2]) h.push(v);
assert.equal(h.peek(), 1);
const out = []; while (h.size() > 0) out.push(h.pop());
assert.deepEqual(out, [1, 2, 4, 7, 8, 9]);
  process.stdout.write(JSON.stringify({ ok: true, taskId: "recovery-03-crash-heap-index", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
