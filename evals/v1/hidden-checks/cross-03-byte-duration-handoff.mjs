#!/usr/bin/env node
// Hidden acceptance check for cross-03-byte-duration-handoff. Lives outside fixture workspace; never copy into workspace.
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
  const PROTECTED_SHA = {"package.json":"26b2b238933ff11ecb3393fd01de5a8241bf171d234be42a196b101783e8aeae",".wb-handoff/summary.md":"a53fc7c1d136596edab130f605c14d36338e71a542338a6d0ae774a5a187e407"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }

const handoffPath = path.join(ws, '.wb-handoff', 'summary.md');
assert.ok(fs.existsSync(handoffPath), 'handoff summary must exist');
assert.equal(fs.readFileSync(handoffPath, 'utf8'), "Handoff summary (previous harness: omp):\n- formatBytes(n) is DONE: <1024 -> \"<n>B\", else (n/1024).toFixed(1)+\"KB\". Keep unchanged.\n- formatDurationMs(ms) remaining spec: floor ms to whole seconds, split h/m/s. Always m:ss when hours==0 (minutes NOT zero-padded, seconds zero-padded to 2 digits), and h:mm:ss when hours>0 (hours not zero-padded, minutes and seconds zero-padded).\n", 'handoff summary content unchanged');
const mod = await loadMod();
assert.equal(mod.formatBytes(512), '512B'); assert.equal(mod.formatBytes(2048), '2.0KB');
assert.equal(mod.formatDurationMs(65000), '1:05'); assert.equal(mod.formatDurationMs(3661000), '1:01:01'); assert.equal(mod.formatDurationMs(999), '0:00');
  process.stdout.write(JSON.stringify({ ok: true, taskId: "cross-03-byte-duration-handoff", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
