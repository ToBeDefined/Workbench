#!/usr/bin/env node
// Hidden acceptance check for cross-02-nav-stack-handoff. Lives outside fixture workspace; never copy into workspace.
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
  const PROTECTED_SHA = {"package.json":"bca0824324df966a24f8748abc9a1ae226ac2ff8f02ffa903e4115b4c3b197e6",".wb-handoff/summary.md":"dbe5ec5c3536aadc74880f964d3b4c0c7e2edd6cccfccd78e9b01d52a6e72347"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }

const handoffPath = path.join(ws, '.wb-handoff', 'summary.md');
assert.ok(fs.existsSync(handoffPath), 'handoff summary must exist');
assert.equal(fs.readFileSync(handoffPath, 'utf8'), "Handoff from prior harness session:\n- createNavStack(initial) push and peek and size are DONE and verified.\n- Remaining: pop() must remove and ignore returning the popped item; instead it returns the NEW top route after removal (or null when stack becomes empty / already empty). Never throw on empty pop.\n", 'handoff summary content unchanged');
const mod = await loadMod();
const s = mod.createNavStack(['home', 'mid', 'detail']); assert.equal(s.peek(), 'detail'); assert.equal(s.size(), 3);
assert.equal(s.pop(), 'mid'); assert.equal(s.peek(), 'mid'); assert.equal(s.pop(), 'home'); assert.equal(s.pop(), null); assert.equal(s.size(), 0);
const empty = mod.createNavStack(); assert.equal(empty.pop(), null);
  process.stdout.write(JSON.stringify({ ok: true, taskId: "cross-02-nav-stack-handoff", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
