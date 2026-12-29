#!/usr/bin/env node
// Hidden acceptance check for cross-05-csv-parse-handoff. Lives outside fixture workspace; never copy into workspace.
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
  const PROTECTED_SHA = {"package.json":"2cba18ac5549a10b482a265fea506fdafa27551834d3ccfb676733964829d050",".wb-handoff/summary.md":"ffed979b4d677f68091b84399581b4ed1be3a42424f08af318efdfcc4c3047f5"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }

const handoffPath = path.join(ws, '.wb-handoff', 'summary.md');
assert.ok(fs.existsSync(handoffPath), 'handoff summary must exist');
assert.equal(fs.readFileSync(handoffPath, 'utf8'), "Handoff context:\n- escapeCsvField(v) is DONE and verified (quotes fields containing comma, quote or newline; doubles internal quotes).\n- toCsvLine(fields) remaining: map escapeCsvField over each field and join with single comma (no trailing newline). Empty array -> \"\".\n", 'handoff summary content unchanged');
const mod = await loadMod();
assert.equal(mod.escapeCsvField('plain'), 'plain'); assert.equal(mod.escapeCsvField('a,b'), '"a,b"');
assert.equal(mod.toCsvLine(['a', 'b"c', 'x,y']), 'a,"b""c","x,y"'); assert.equal(mod.toCsvLine([]), '');
  process.stdout.write(JSON.stringify({ ok: true, taskId: "cross-05-csv-parse-handoff", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
