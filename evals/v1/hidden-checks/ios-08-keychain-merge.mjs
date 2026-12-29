#!/usr/bin/env node
// Hidden acceptance check for ios-08-keychain-merge. Lives outside fixture workspace; never copy into workspace.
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
  const PROTECTED_SHA = {"package.json":"148038387d31d3745d9456ae532c54a084527d3306c299b77503d120e38c94dc"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }

const { applyAttributePatch } = await loadMod();
const cur = { a: 1, b: 2 };
const p = { b: undefined, c: 3, d: undefined };
const r = applyAttributePatch(cur, p);
assert.deepEqual(r, { a: 1, c: 3 });
assert.deepEqual(cur, { a: 1, b: 2 });
assert.deepEqual(p, { b: undefined, c: 3, d: undefined });
  process.stdout.write(JSON.stringify({ ok: true, taskId: "ios-08-keychain-merge", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
