#!/usr/bin/env node
// Hidden acceptance script for ios-03-deeplink-route. Lives outside task workspace; never edited by agents.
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
  assert.deepEqual(mod.parseAppDeepLink('wbapp://settings?tab=privacy&lang=zh'), { screen: 'settings', params: { tab: 'privacy', lang: 'zh' } });
  assert.deepEqual(mod.parseAppDeepLink('wbapp://profile/'), { screen: 'profile', params: {} });
  assert.deepEqual(mod.parseAppDeepLink('wbapp://checkout?coupon=A%20B'), { screen: 'checkout', params: { coupon: 'A B' } });
  assert.equal(mod.parseAppDeepLink('https://settings?tab=1'), null);
  assert.equal(mod.parseAppDeepLink('http://profile'), null);
  assert.equal(mod.parseAppDeepLink('wbapp://unknown'), null);
  assert.equal(mod.parseAppDeepLink('wbapp://settings/extra?x=1'), null);
  assert.equal(mod.parseAppDeepLink('not a url at all'), null);
  assert.equal(mod.parseAppDeepLink(null), null);
  process.stdout.write(JSON.stringify({ ok: true, taskId: 'ios-03-deeplink-route', hiddenCheck: true }) + '\n');
} catch (err) {
  process.stderr.write(String(err && err.stack ? err.stack : err) + '\n');
  process.exit(1);
}
