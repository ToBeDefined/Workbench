#!/usr/bin/env node
// Hidden acceptance script for ios-08-back-stack. Lives outside task workspace; never edited by agents.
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
  assert.throws(() => mod.createNavStack(''), TypeError);
  assert.throws(() => mod.createNavStack(null), TypeError);
  const nav = mod.createNavStack('home');
  assert.equal(nav.current(), 'home');
  assert.equal(nav.canPop(), false);
  assert.equal(nav.pop(), null, 'popping root returns null');
  assert.deepEqual(nav.entries(), ['home'], 'root remains after root pop');
  assert.equal(nav.push('detail'), 'detail');
  assert.equal(nav.canPop(), true);
  assert.equal(nav.replace('settings'), 'settings');
  assert.deepEqual(nav.entries(), ['home', 'settings']);
  const copy = nav.entries(); copy.push('mutated');
  assert.deepEqual(nav.entries(), ['home', 'settings'], 'entries() returns defensive copy');
  assert.equal(nav.pop(), 'settings');
  assert.equal(nav.pop(), null);
  assert.throws(() => nav.push(''), TypeError);
  process.stdout.write(JSON.stringify({ ok: true, taskId: 'ios-08-back-stack', hiddenCheck: true }) + '\n');
} catch (err) {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
}
