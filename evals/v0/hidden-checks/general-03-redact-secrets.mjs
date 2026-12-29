#!/usr/bin/env node
// Hidden acceptance script for general-03-redact-secrets. Lives outside task workspace; never edited by agents.
import assert from 'node:assert/strict';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const wsIdx = process.argv.indexOf('--workspace');
if (wsIdx < 0 || !process.argv[wsIdx + 1]) {
  process.stderr.write('Usage: node hidden-check.mjs --workspace <candidateWorkspaceDir>\n');
  process.exit(2);
}
const ws = path.resolve(process.argv[wsIdx + 1]);
const mod = await import(pathToFileURL(path.join(ws, 'src', 'index.js')).href);

try {
  const out = mod.redactSecrets('login token=abcd1234efgh next api_key=TOPSECRET99 password=pw12345');
  assert.equal(out, 'login token=*** next api_key=*** password=***');
  const auth = mod.redactSecrets('Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.sig and again Bearer abc.def.ghi');
  assert.equal(auth, 'Authorization: Bearer *** and again Bearer ***');
  const bare = mod.redactSecrets('key sk-ABCDEFGHIJKLMNOPQRSTUVWX123456 found');
  assert.equal(bare, 'key *** found');
  const keep = mod.redactSecrets('token_count=5 password_policy=strict monkey_token=1');
  assert.equal(keep, 'token_count=5 password_policy=strict monkey_token=1', 'lookalike keys must not be redacted');
  const quoted = mod.redactSecrets('token="sec ret"');
  assert.equal(quoted, 'token="***"', 'quoted token value redacted preserving quotes: ' + quoted);
  assert.ok(!mod.redactSecrets('apikey=SUPERSECRETVALUE').includes('SUPER'), 'no secret substring remains');
  process.stdout.write(JSON.stringify({ ok: true, taskId: 'general-03-redact-secrets', hiddenCheck: true }) + '\n');
} catch (err) {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
}
