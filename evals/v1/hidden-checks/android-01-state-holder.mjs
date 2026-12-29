#!/usr/bin/env node
// Hidden acceptance check for android-01-state-holder. Lives outside fixture workspace; never copy into workspace.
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
  const PROTECTED_SHA = {"package.json":"83ad9182cb42d91aba10ee15ee522e3d1412bdd09d85f949f865af08c31b27d3"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }

const { createStateHolder } = await loadMod();
const h = createStateHolder({ count: 1, label: 'x' });
const s = h.snapshot(); s.count = 99;
assert.equal(h.snapshot().count, 1);
h.patch({ count: 5 });
assert.equal(h.rotate().count, 5);
assert.equal(h.snapshot().count, 5);
h.destroy();
assert.throws(() => h.snapshot(), Error);
assert.throws(() => h.patch({ a: 1 }), Error);
  process.stdout.write(JSON.stringify({ ok: true, taskId: "android-01-state-holder", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
