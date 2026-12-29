#!/usr/bin/env node
// Hidden acceptance check for ios-02-notification-dedup. Lives outside fixture workspace; never copy into workspace.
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
  const PROTECTED_SHA = {"package.json":"e7f575e1d3df949fa3a3f9d29704c776a90db380f72a7f67933f8c9f8c84b1d3"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }

const { createDeduper } = await loadMod();
let t = 1000;
const d = createDeduper(500, () => t);
assert.equal(d('push-1'), true);
t += 100;
assert.equal(d('push-1'), false);
assert.equal(d('push-2'), true);
t += 100;
assert.equal(d('push-1'), false, 'suppressed call must not extend window');
t = 1500;
assert.equal(d('push-1'), true, 'exactly windowMs elapsed allows again');
t += 499;
assert.equal(d('push-1'), false);
  process.stdout.write(JSON.stringify({ ok: true, taskId: "ios-02-notification-dedup", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
