#!/usr/bin/env node
// Hidden acceptance script for android-06-deep-link. Lives outside task workspace; never edited by agents.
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
  assert.deepEqual(mod.resolveVerifiedAppLink('https://trusted.com/orders/42?ref=email', ['trusted.com']), { route: '/orders/42', params: { ref: 'email' } });
  assert.deepEqual(mod.resolveVerifiedAppLink('https://TRUSTED.com/path', ['Trusted.com']), { route: '/path', params: {} });
  assert.equal(mod.resolveVerifiedAppLink('http://trusted.com/orders', ['trusted.com']), null, 'http rejected');
  assert.equal(mod.resolveVerifiedAppLink('https://eviltrusted.com/orders', ['trusted.com']), null, 'suffix lookalike host rejected');
  assert.equal(mod.resolveVerifiedAppLink('https://sub.trusted.com/orders', ['trusted.com']), null, 'unlisted subdomain rejected');
  assert.equal(mod.resolveVerifiedAppLink('intent://trusted.com/x', ['trusted.com']), null);
  assert.equal(mod.resolveVerifiedAppLink('javascript:alert(1)', ['trusted.com']), null);
  assert.equal(mod.resolveVerifiedAppLink(':::not a url', ['trusted.com']), null);
  assert.equal(mod.resolveVerifiedAppLink('https://trusted.com/', []), null);
  process.stdout.write(JSON.stringify({ ok: true, taskId: 'android-06-deep-link', hiddenCheck: true }) + '\n');
} catch (err) {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
}
