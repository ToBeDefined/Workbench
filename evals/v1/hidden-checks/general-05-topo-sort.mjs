#!/usr/bin/env node
// Hidden acceptance check for general-05-topo-sort. Lives outside fixture workspace; never copy into workspace.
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
  const PROTECTED_SHA = {"package.json":"b8faf1dd769f4dc85a1ea3e640868acecfb44d1588ae0e78ef262ebf77931540"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }

const { topoSort } = await loadMod();
assert.deepEqual(topoSort(['b', 'a', 'c'], [['a', 'b'], ['b', 'c']]), ['a', 'b', 'c']);
assert.deepEqual(topoSort(['b', 'a', 'c'], []), ['a', 'b', 'c']);
assert.equal(topoSort(['a', 'b'], [['a', 'b'], ['b', 'a']]), null);
assert.equal(topoSort(['a'], [['a', 'a']]), null);
assert.throws(() => topoSort(['a'], [['a', 'z']]), Error);
  process.stdout.write(JSON.stringify({ ok: true, taskId: "general-05-topo-sort", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
