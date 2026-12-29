#!/usr/bin/env node
// Hidden acceptance check for general-03-query-string. Lives outside fixture workspace; never copy into workspace.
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
  const PROTECTED_SHA = {"package.json":"51744b75e46b7511d3e736dcea25e8f7608e30e159e9e5af1a57b2caae63d83a"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }

const { parseQuery } = await loadMod();
assert.deepEqual(parseQuery('?a=1&a=2&b=hello+world&flag&empty='), { a: ['1', '2'], b: 'hello world', flag: '', empty: '' });
assert.deepEqual(parseQuery('x=%E4%B8%AD'), { x: '中' });
assert.deepEqual(parseQuery('a=1&a=2&a=3'), { a: ['1', '2', '3'] });
assert.deepEqual(parseQuery(''), {});
  process.stdout.write(JSON.stringify({ ok: true, taskId: "general-03-query-string", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
