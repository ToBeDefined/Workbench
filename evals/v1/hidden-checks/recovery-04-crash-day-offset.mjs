#!/usr/bin/env node
// Hidden acceptance check for recovery-04-crash-day-offset. Lives outside fixture workspace; never copy into workspace.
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
  const PROTECTED_SHA = {"package.json":"d7f14d0d6efa2ec265338ade8e0d90de2c04417822cf3f8b5081f6b7899cd6c8",".wb-journal/crash.log":"cdaad6f024493e3f2adaa507f6f81e7e32bb7507f5422d99d807d81f8add7684"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }
const mod = await loadMod();
const base = Date.parse('2026-01-01T16:30:00Z');
assert.equal(mod.dayKeyForOffset(base, 480), '2026-01-02');
assert.equal(mod.dayKeyForOffset(base, 0), '2026-01-01');
assert.equal(mod.dayKeyForOffset(base, -360), '2026-01-01');
assert.throws(() => mod.dayKeyForOffset(NaN, 0), Error);
  process.stdout.write(JSON.stringify({ ok: true, taskId: "recovery-04-crash-day-offset", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
