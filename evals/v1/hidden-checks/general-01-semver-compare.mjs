#!/usr/bin/env node
// Hidden acceptance check for general-01-semver-compare. Lives outside fixture workspace; never copy into workspace.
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
  const PROTECTED_SHA = {"package.json":"e0f8a265aa26f56a443e7e8410e6f55f68344192736592cfcfcae9315e376270"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }

const { compareSemver } = await loadMod();
assert.equal(compareSemver('1.0.0', '1.0.0'), 0);
assert.ok(compareSemver('2.0.0', '10.0.0') < 0);
assert.ok(compareSemver('1.0.0-alpha', '1.0.0') < 0);
assert.ok(compareSemver('1.0.0-alpha.2', '1.0.0-alpha.10') < 0);
assert.ok(compareSemver('1.0.0-1', '1.0.0-alpha') < 0);
assert.ok(compareSemver('1.0.0-alpha', '1.0.0-alpha.1') < 0);
assert.throws(() => compareSemver('1.0', '1.0.0'), Error);
  process.stdout.write(JSON.stringify({ ok: true, taskId: "general-01-semver-compare", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
