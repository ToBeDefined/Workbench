#!/usr/bin/env node
// Hidden acceptance check for android-05-lifecycle-machine. Lives outside fixture workspace; never copy into workspace.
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
  const PROTECTED_SHA = {"package.json":"8d4c396731ed998a8b0296384cdf828c7b01dc696bd541c6e6c14e919dc5cfad"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }

const { createLifecycle } = await loadMod();
const l = createLifecycle();
assert.equal(l.getState(), 'init');
assert.equal(l.transition('onStart'), false);
assert.equal(l.transition('onCreate'), true);
assert.equal(l.transition('onCreate'), false);
assert.equal(l.transition('onStart'), true);
assert.equal(l.transition('onStop'), true);
assert.equal(l.transition('onDestroy'), true);
assert.equal(l.getState(), 'destroyed');
assert.equal(l.transition('onCreate'), false);
assert.equal(l.getState(), 'destroyed');
  process.stdout.write(JSON.stringify({ ok: true, taskId: "android-05-lifecycle-machine", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
