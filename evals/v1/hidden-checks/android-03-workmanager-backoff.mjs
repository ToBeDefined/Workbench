#!/usr/bin/env node
// Hidden acceptance check for android-03-workmanager-backoff. Lives outside fixture workspace; never copy into workspace.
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
  const PROTECTED_SHA = {"package.json":"90e682b5c7729c0e1d96097020e8e17f291fa41d0b059e552d26a6efcfa265f0"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }

const { computeWorkBackoff } = await loadMod();
assert.equal(computeWorkBackoff({ attempt: 0, policy: 'exponential', baseMs: 30000 }), 30000);
assert.equal(computeWorkBackoff({ attempt: 2, policy: 'exponential', baseMs: 30000 }), 120000);
assert.equal(computeWorkBackoff({ attempt: 10, policy: 'exponential', baseMs: 30000 }), 600000);
assert.equal(computeWorkBackoff({ attempt: 3, policy: 'linear', baseMs: 1000 }), 4000);
assert.throws(() => computeWorkBackoff({ attempt: -1 }), Error);
  process.stdout.write(JSON.stringify({ ok: true, taskId: "android-03-workmanager-backoff", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
