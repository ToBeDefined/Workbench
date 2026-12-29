#!/usr/bin/env node
// Hidden acceptance check for ios-07-touch-throttle. Lives outside fixture workspace; never copy into workspace.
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
  const PROTECTED_SHA = {"package.json":"d9f989abb8808863691538c246366125cd7039292b9dc8b95e184691a2b2a735"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }

const { createLeadingThrottle } = await loadMod();
let t = 100;
let calls = 0;
const f = createLeadingThrottle((x) => { calls += 1; return x * 2; }, 50, () => t);
assert.equal(f(3), 6);
t += 10;
assert.equal(f(5), undefined);
assert.equal(calls, 1);
t += 40;
assert.equal(f(7), 14);
assert.equal(calls, 2);
t += 49;
assert.equal(f(9), undefined);
t += 1;
assert.equal(f(11), 22);
  process.stdout.write(JSON.stringify({ ok: true, taskId: "ios-07-touch-throttle", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
