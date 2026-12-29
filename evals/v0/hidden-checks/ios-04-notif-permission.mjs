#!/usr/bin/env node
// Hidden acceptance script for ios-04-notif-permission. Lives outside task workspace; never edited by agents.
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
  assert.equal(mod.nextPermissionState('notDetermined', 'grantProvisional'), 'provisional');
  assert.equal(mod.nextPermissionState('provisional', 'grant'), 'authorized');
  assert.equal(mod.nextPermissionState('notDetermined', 'deny'), 'denied');
  assert.equal(mod.nextPermissionState('denied', 'grant'), 'denied');
  assert.equal(mod.nextPermissionState('denied', 'grantProvisional'), 'denied');
  assert.equal(mod.nextPermissionState('denied', 'request'), 'denied');
  assert.equal(mod.nextPermissionState('denied', 'settingsEnable'), 'authorized');
  assert.equal(mod.nextPermissionState('authorized', 'revoke'), 'denied');
  assert.equal(mod.nextPermissionState('authorized', 'deny'), 'denied');
  assert.throws(() => mod.nextPermissionState('bogusState', 'grant'), Error);
  assert.throws(() => mod.nextPermissionState('authorized', 'bogusEvent'), Error);
  process.stdout.write(JSON.stringify({ ok: true, taskId: 'ios-04-notif-permission', hiddenCheck: true }) + '\n');
} catch (err) {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
}
