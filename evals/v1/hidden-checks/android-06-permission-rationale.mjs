#!/usr/bin/env node
// Hidden acceptance check for android-06-permission-rationale. Lives outside fixture workspace; never copy into workspace.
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
  const PROTECTED_SHA = {"package.json":"f08e48e1c965ff0d4d2e3c8b49a92e431777139c2d27e84e3eccdf4b88f9f7bc"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }

const { shouldShowPermissionRationale } = await loadMod();
assert.equal(shouldShowPermissionRationale({ granted: true, requestedBefore: true }), false);
assert.equal(shouldShowPermissionRationale({ permanentlyDenied: true, requestedBefore: true }), false);
assert.equal(shouldShowPermissionRationale({ requestedBefore: false }), false);
assert.equal(shouldShowPermissionRationale({ requestedBefore: true }), true);
  process.stdout.write(JSON.stringify({ ok: true, taskId: "android-06-permission-rationale", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
