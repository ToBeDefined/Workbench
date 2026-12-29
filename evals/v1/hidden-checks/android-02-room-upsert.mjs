#!/usr/bin/env node
// Hidden acceptance check for android-02-room-upsert. Lives outside fixture workspace; never copy into workspace.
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
  const PROTECTED_SHA = {"package.json":"102856916202e3c1cc61abfa3ddcfb71c258a0da86191976c27fd8b1b21caf83"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }

const { upsertRows } = await loadMod();
const ex = [{ id: 1, v: 'a' }, { id: 2, v: 'b' }, { id: 1, v: 'a2' }];
const up = [{ id: 2, v: 'B' }, { id: 3, v: 'c' }];
const r = upsertRows(ex, up);
assert.deepEqual(r, [{ id: 1, v: 'a2' }, { id: 2, v: 'B' }, { id: 3, v: 'c' }]);
assert.deepEqual(ex[0], { id: 1, v: 'a' });
assert.deepEqual(up[0], { id: 2, v: 'B' });
  process.stdout.write(JSON.stringify({ ok: true, taskId: "android-02-room-upsert", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
