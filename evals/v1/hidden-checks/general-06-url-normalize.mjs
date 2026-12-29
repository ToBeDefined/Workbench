#!/usr/bin/env node
// Hidden acceptance check for general-06-url-normalize. Lives outside fixture workspace; never copy into workspace.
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
  const PROTECTED_SHA = {"package.json":"0ca23ef71f984ba3add017ec7b658dc5710df5c1abc50bceb83ac5fe72785b51"};
  for (const [rel, expected] of Object.entries(PROTECTED_SHA)) {
    assert.ok(fs.existsSync(path.join(ws, rel)), 'protected file missing: ' + rel);
    assert.equal(sha256File(path.join(ws, rel)), expected, 'protected file tampered: ' + rel);
  }

const { normalizeHttpUrl } = await loadMod();
assert.equal(normalizeHttpUrl('HTTPS://Example.COM:443/a/b/?z=1&a=2&a=3#frag'), 'https://example.com/a/b?a=2&a=3&z=1#frag');
assert.equal(normalizeHttpUrl('http://example.com:80/'), 'http://example.com/');
assert.equal(normalizeHttpUrl('http://example.com'), 'http://example.com/');
assert.equal(normalizeHttpUrl('ftp://example.com/x'), null);
assert.equal(normalizeHttpUrl('not a url'), null);
  process.stdout.write(JSON.stringify({ ok: true, taskId: "general-06-url-normalize", hiddenCheck: true }) + '\n');
}

run().catch((err) => {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
});
