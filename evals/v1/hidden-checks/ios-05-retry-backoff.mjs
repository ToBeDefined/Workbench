#!/usr/bin/env node
// Hidden acceptance check for ios-05-retry-backoff. Lives outside fixture workspace; never copy into workspace.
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
  const PROTECTED_SHA = {"package.json":"a96848804b65a842043da7ecbe05517e876e278900f2a396a1480f0d8e35ed17"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }

const { backoffSchedule } = await loadMod();
assert.deepEqual(backoffSchedule(3, 100, 2), [100, 200, 400]);
assert.deepEqual(backoffSchedule(4, 50, 1.5), [50, 75, 112, 168]);
assert.deepEqual(backoffSchedule(0), []);
assert.deepEqual(backoffSchedule(-3), []);
assert.deepEqual(backoffSchedule(2), [100, 200]);
  process.stdout.write(JSON.stringify({ ok: true, taskId: "ios-05-retry-backoff", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
