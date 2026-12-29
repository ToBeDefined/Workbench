#!/usr/bin/env node
// Hidden acceptance check for cross-04-clamp-range-handoff. Lives outside fixture workspace; never copy into workspace.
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
  const PROTECTED_SHA = {"package.json":"9a6b59f4cb506b709340e856e9cd30d0c376d75fe6470a08695f91680a7bc513",".wb-handoff/summary.md":"13e122266605c598077e0e3fb8124c3bd8400819b9ef222e2d2496080da95512"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }

const handoffPath = path.join(ws, '.wb-handoff', 'summary.md');
assert.ok(fs.existsSync(handoffPath), 'handoff summary must exist');
assert.equal(fs.readFileSync(handoffPath, 'utf8'), "Handoff from previous session:\n- clamp(v, min, max) is verified complete.\n- normalizeRange(lo, hi, min, max) remaining: first swap so smaller endpoint is first, then clamp BOTH endpoints independently to [min, max], return array [loClamped, hiClamped]. Example normalizeRange(20, -5, 0, 10) -> [0, 10].\n", 'handoff summary content unchanged');
const mod = await loadMod();
assert.equal(mod.clamp(15, 0, 10), 10); assert.equal(mod.clamp(-2, 0, 10), 0);
assert.deepEqual(mod.normalizeRange(9, 2, 0, 10), [2, 9]); assert.deepEqual(mod.normalizeRange(-5, 20, 0, 10), [0, 10]);
  process.stdout.write(JSON.stringify({ ok: true, taskId: "cross-04-clamp-range-handoff", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
