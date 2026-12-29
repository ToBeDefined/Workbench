#!/usr/bin/env node
// Hidden acceptance check for ios-03-safe-area-stack. Lives outside fixture workspace; never copy into workspace.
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
  const PROTECTED_SHA = {"package.json":"d0d1bd4cea100f31900ef13183cdec404978109590e6c5ddc1ad6b0ee917db49"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }

const { layoutVerticalStack } = await loadMod();
const hs = [40, 20, 30];
const out = layoutVerticalStack(hs, 44, 10);
assert.deepEqual(out, [{ top: 44, bottom: 84 }, { top: 94, bottom: 114 }, { top: 124, bottom: 154 }]);
assert.deepEqual(hs, [40, 20, 30]);
assert.deepEqual(layoutVerticalStack([10]), [{ top: 0, bottom: 10 }]);
assert.deepEqual(layoutVerticalStack([], 50, 8), []);
  process.stdout.write(JSON.stringify({ ok: true, taskId: "ios-03-safe-area-stack", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
