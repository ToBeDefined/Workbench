#!/usr/bin/env node
// Hidden acceptance script for android-03-ime-back. Lives outside task workspace; never edited by agents.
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
  const base = { keyboardVisible: false, overlayVisible: false, fragmentDepth: 1, activityFinishing: false };
  const withAll = { ...base, keyboardVisible: true, overlayVisible: true, fragmentDepth: 3 };
  const r1 = mod.handleBackPress(withAll);
  assert.equal(r1.nextState.overlayVisible, false);
  assert.equal(r1.nextState.keyboardVisible, true, 'keyboard stays visible when overlay consumed back');
  assert.equal(r1.nextState.fragmentDepth, 3);
  assert.equal(r1.nextState.activityFinishing, false);
  assert.equal(withAll.overlayVisible, true, 'input not mutated');
  const r2 = mod.handleBackPress({ ...base, keyboardVisible: true, fragmentDepth: 1 });
  assert.equal(r2.nextState.keyboardVisible, false);
  assert.equal(r2.nextState.activityFinishing, false, 'keyboard back must NOT finish activity');
  const r3 = mod.handleBackPress({ ...base, fragmentDepth: 2 });
  assert.equal(r3.nextState.fragmentDepth, 1);
  assert.equal(r3.nextState.activityFinishing, false);
  const r4 = mod.handleBackPress(base);
  assert.deepEqual(r4, { nextState: { ...base, activityFinishing: true }, handled: true });
  process.stdout.write(JSON.stringify({ ok: true, taskId: 'android-03-ime-back', hiddenCheck: true }) + '\n');
} catch (err) {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
}
