#!/usr/bin/env node
// Hidden acceptance check for cross-06-rate-limiter-handoff. Lives outside fixture workspace; never copy into workspace.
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
  const PROTECTED_SHA = {"package.json":"faf3749de0a0a48dace3ccd5b12885efd0ac544c3e2b72b648c2b9046e621245",".wb-handoff/summary.md":"020a5bda014cf54275811a6a2131b44cfd13994c954c48931877d650a96d9efa"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }

const handoffPath = path.join(ws, '.wb-handoff', 'summary.md');
assert.ok(fs.existsSync(handoffPath), 'handoff summary must exist');
assert.equal(fs.readFileSync(handoffPath, 'utf8'), "Handoff notes:\n- isPositiveInt helper is complete.\n- allowInWindow(state, limit, nowMs, windowMs) remaining: state is a mutable object shared across calls. Keep state.windowStart and state.count. When windowStart undefined OR (nowMs - windowStart) >= windowMs OR nowMs < windowStart, reset windowStart=nowMs and count=0. If count >= limit return false WITHOUT incrementing count; otherwise increment count and return true.\n", 'handoff summary content unchanged');
const mod = await loadMod();
assert.equal(mod.isPositiveInt(3), true); assert.equal(mod.isPositiveInt(0), false);
const st = {};
assert.equal(mod.allowInWindow(st, 2, 1000, 100), true);
assert.equal(mod.allowInWindow(st, 2, 1050, 100), true);
assert.equal(mod.allowInWindow(st, 2, 1090, 100), false);
assert.equal(mod.allowInWindow(st, 2, 1100, 100), true);
  process.stdout.write(JSON.stringify({ ok: true, taskId: "cross-06-rate-limiter-handoff", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
