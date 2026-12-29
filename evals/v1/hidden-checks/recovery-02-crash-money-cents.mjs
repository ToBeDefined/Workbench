#!/usr/bin/env node
// Hidden acceptance check for recovery-02-crash-money-cents. Lives outside fixture workspace; never copy into workspace.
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
  const PROTECTED_SHA = {"package.json":"c974dc992cddfa2ef8539ec4c674ab43d864052fe2b893a014e451de37cfb18d",".wb-journal/crash.log":"3eb3704b78d48b9c0aed7dae359f45f73b076d4b6f58de873cddf7b41325e0ab"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }
const mod = await loadMod();
assert.equal(mod.formatMoneyCents(123456), '$1,234.56');
assert.equal(mod.formatMoneyCents(-123456, 'CNY'), '-¥1,234.56');
assert.equal(mod.formatMoneyCents(5, 'EUR'), '€0.05');
assert.equal(mod.formatMoneyCents(0), '$0.00');
assert.throws(() => mod.formatMoneyCents(1.5), Error);
  process.stdout.write(JSON.stringify({ ok: true, taskId: "recovery-02-crash-money-cents", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
