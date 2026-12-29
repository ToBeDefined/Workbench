#!/usr/bin/env node
// Hidden acceptance check for recovery-06-crash-idempotent-once. Lives outside fixture workspace; never copy into workspace.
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
  const PROTECTED_SHA = {"package.json":"9036f8af82b307232f1a1bed1da0372c34cc3356961396bfaca4a1686229087f",".wb-journal/crash.log":"60b2a27cfa9852b1a9dad3140b4bc86601515b5e945e6002bb7c1385ea0bd47e"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }
const mod = await loadMod();
const r = mod.createOncePerKey();
let runs = 0;
const results = await Promise.all([r.runOnce('k1', async () => { runs += 1; return 42; }), r.runOnce('k1', async () => { runs += 1; return 43; }), r.runOnce('k1', async () => { runs += 1; return 44; })]);
assert.equal(runs, 1);
assert.deepEqual(results, [42, 42, 42]);
const again = await r.runOnce('k1', async () => 99);
assert.equal(again, 42); assert.equal(runs, 1);
const other = await r.runOnce('k2', async () => { runs += 1; return 7; });
assert.equal(other, 7); assert.equal(runs, 2);
  process.stdout.write(JSON.stringify({ ok: true, taskId: "recovery-06-crash-idempotent-once", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
