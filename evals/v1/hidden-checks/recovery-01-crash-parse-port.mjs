#!/usr/bin/env node
// Hidden acceptance check for recovery-01-crash-parse-port. Lives outside fixture workspace; never copy into workspace.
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
  const PROTECTED_SHA = {"package.json":"c031e878987fe8829b7d07cbcce4ee88a72b0d852f395d3607a0f981c3f3e815",".wb-journal/crash.log":"cb1025f592f022adaf1f42c1ddf947bbeac796a30b21724002496dd86430440a"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }
const mod = await loadMod();
assert.deepEqual(mod.parseEndpoint('localhost:8080'), { host: 'localhost', port: 8080 });
assert.equal(mod.parseEndpoint(undefined), null);
assert.equal(mod.parseEndpoint('   '), null);
assert.equal(mod.parseEndpoint('host:0'), null);
assert.equal(mod.parseEndpoint('host:70000'), null);
assert.equal(mod.parseEndpoint('host:abc'), null);
assert.equal(mod.parseEndpoint('host:8080:1'), null);
  process.stdout.write(JSON.stringify({ ok: true, taskId: "recovery-01-crash-parse-port", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
