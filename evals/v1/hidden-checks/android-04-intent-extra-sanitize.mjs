#!/usr/bin/env node
// Hidden acceptance check for android-04-intent-extra-sanitize. Lives outside fixture workspace; never copy into workspace.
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
  const PROTECTED_SHA = {"package.json":"6a65f8d95a5a68f3109efb2bafb6abbbc2d728c390233631a47a6d6ed05b590f"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }

const { sanitizeIntentExtras } = await loadMod();
const r = sanitizeIntentExtras({ a: 'ok', b: 3, c: true, d: null, e: undefined, f: NaN, g: Infinity, h: { x: 1 }, i: () => 1, j: [1], long: 'z'.repeat(300) });
assert.deepEqual(r, { a: 'ok', b: 3, c: true, long: 'z'.repeat(256) });
  process.stdout.write(JSON.stringify({ ok: true, taskId: "android-04-intent-extra-sanitize", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
