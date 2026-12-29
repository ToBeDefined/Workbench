#!/usr/bin/env node
// Hidden acceptance check for android-08-share-filter. Lives outside fixture workspace; never copy into workspace.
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
  const PROTECTED_SHA = {"package.json":"d1c1db1c2e5e9d8aab7f7d7a4d0539342b4772e07e2d66df920d459b5fe2a24e"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }

const { filterShareTargets } = await loadMod();
const ts = [
  { id: 'a', mimeTypes: ['image/png', 'text/plain'] },
  { id: 'b', mimeTypes: ['image/jpeg'] },
  { id: 'c', mimeTypes: ['application/pdf'] },
];
assert.deepEqual(filterShareTargets(ts, 'image/', ['b']).map((t) => t.id), ['a']);
assert.deepEqual(filterShareTargets(ts, 'text/plain').map((t) => t.id), ['a']);
  process.stdout.write(JSON.stringify({ ok: true, taskId: "android-08-share-filter", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
