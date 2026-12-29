#!/usr/bin/env node
// Hidden acceptance check for recovery-05-crash-batch-partial. Lives outside fixture workspace; never copy into workspace.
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
  const PROTECTED_SHA = {"package.json":"2c051dad4523c241f4684867071007248633f7cf0cd05395a291a0b44bc17ba4",".wb-journal/crash.log":"4cb3f9450ad10d3ca919f971b3dd30a68a6992b0b8b320d2819b12c426e2dbd0"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }
const mod = await loadMod();
let calls = 0;
const r = await mod.runSettledBatch([1, 2, 3, 4], async (x) => { calls += 1; if (x === 2) throw new Error('boom'); return x * 10; });
assert.equal(calls, 4);
assert.deepEqual(r.map((x) => x.status), ['fulfilled', 'rejected', 'fulfilled', 'fulfilled']);
assert.equal(r[0].value, 10); assert.equal(r[1].reason.message, 'boom'); assert.equal(r[3].value, 40);
  process.stdout.write(JSON.stringify({ ok: true, taskId: "recovery-05-crash-batch-partial", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
