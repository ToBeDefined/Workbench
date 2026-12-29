#!/usr/bin/env node
// Hidden acceptance check for ios-01-lru-eviction. Lives outside fixture workspace; never copy into workspace.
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
  const PROTECTED_SHA = {"package.json":"4e8e2d5cb26b9464c40770fe58c61b61d56c7ec49b1a74df4564aedb4eece571"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }

const { createLruCache } = await loadMod();
assert.throws(() => createLruCache(0), Error);
assert.throws(() => createLruCache(2.5), Error);
const c = createLruCache(2);
c.set('a', 1); c.set('b', 2);
assert.equal(c.get('a'), 1);
c.set('c', 3);
assert.equal(c.get('b'), undefined, 'b was LRU after get(a) so must be evicted');
assert.equal(c.get('a'), 1);
assert.equal(c.get('c'), 3);
c.set('a', 10);
assert.equal(c.get('a'), 10);
assert.equal(c.size(), 2);
const d = createLruCache(1);
d.set('x', 1); d.set('x', 2);
assert.equal(d.size(), 1);
assert.equal(d.get('missing'), undefined);
  process.stdout.write(JSON.stringify({ ok: true, taskId: "ios-01-lru-eviction", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
