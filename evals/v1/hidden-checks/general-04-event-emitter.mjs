#!/usr/bin/env node
// Hidden acceptance check for general-04-event-emitter. Lives outside fixture workspace; never copy into workspace.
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
  const PROTECTED_SHA = {"package.json":"56675a9c6d662a416b36eba076d6b3572e3fd0bc8c3c04759475a7bdc57379f7"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }

const { createEmitter } = await loadMod();
const em = createEmitter();
const calls = [];
let offB = null;
let gen = 0;
em.on('x', () => { calls.push('a'); gen += 1; const myGen = gen; em.on('x', () => calls.push('late' + myGen)); offB(); });
offB = em.on('x', () => calls.push('b'));
const offC = em.on('x', (v) => calls.push('c' + v));
assert.equal(em.emit('x', 1), 2);
assert.deepEqual(calls, ['a', 'c1']);
calls.length = 0;
const n2 = em.emit('x', 2);
assert.ok(n2 >= 2);
assert.equal(calls.includes('b'), false);
assert.equal(calls.includes('late1'), true, 'listener added during previous emit SHOULD run on next emit');
assert.equal(calls.includes('late2'), false, 'listener added during current emit must NOT run in current emit');
offC(); offC();
  process.stdout.write(JSON.stringify({ ok: true, taskId: "general-04-event-emitter", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
