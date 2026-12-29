import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { WEB_API_ROUTES, WEB_API_PATHS, resolvePathTemplate } from '../src/api.js';

const here = path.dirname(fileURLToPath(import.meta.url));
const webRoot = path.resolve(here, '..');
const repoRoot = path.resolve(webRoot, '..', '..');

function extractRouteEntriesFromSource(sourceText, constName) {
  const re = new RegExp(`export\\s+const\\s+${constName}\\s*=\\s*\\{([\\s\\S]*?)\\}\\s*as\\s+const`);
  const m = sourceText.match(re);
  assert.ok(m, `${constName} literal object found in contract source`);
  const entries = {};
  const entryRe = /(\w+):\s*'([A-Z]+)\s+([^']+)'/g;
  for (const item of m[1].matchAll(entryRe)) {
    entries[item[1]] = item[3];
  }
  return entries;
}

test('WEB_API_ROUTES and WEB_API_PATHS match REMOTE_WEB_ROUTES & WEB_API_ROUTES contract literally', () => {
  const coreSource = fs.readFileSync(path.join(repoRoot, 'packages/contracts/src/control/core.ts'), 'utf8');
  const remoteSource = fs.readFileSync(path.join(repoRoot, 'packages/contracts/src/control/remote.ts'), 'utf8');
  const apiSource = fs.readFileSync(path.join(webRoot, 'src/api.js'), 'utf8');

  const corePaths = extractRouteEntriesFromSource(coreSource, 'WEB_API_ROUTES');
  assert.ok(remoteSource.includes('export const REMOTE_WEB_ROUTES = WEB_API_ROUTES'), 'REMOTE_WEB_ROUTES is exact alias of WEB_API_ROUTES');

  const expectedEntries = Object.entries(corePaths).map(([k, p]) => [k, p]).sort(([a], [b]) => a.localeCompare(b));
  const actualEntries = Object.entries(WEB_API_ROUTES).sort(([a], [b]) => a.localeCompare(b));
  assert.deepEqual(actualEntries, expectedEntries, 'route keys and :id templates match contract one-to-one');

  const expectedPaths = Object.values(corePaths).sort();
  assert.deepEqual(Object.values(WEB_API_ROUTES).slice().sort(), expectedPaths);
  assert.deepEqual(Object.values(WEB_API_PATHS).slice().sort(), expectedPaths);

  // Path set equality (ignoring duplicate path literal shared by tasks and taskCreate).
  assert.deepEqual(new Set(Object.values(WEB_API_PATHS)), new Set(Object.values(corePaths)));

  for (const [key, pathPart] of Object.entries(corePaths)) {
    assert.equal(WEB_API_ROUTES[key], pathPart);
  }

  // Verify parameterized templates render with encodeURIComponent like remoteApiPath.
  assert.equal(resolvePathTemplate(WEB_API_ROUTES.gateResolve, { id: 'a/b c' }), '/api/v1/gates/a%2Fb%20c/resolve');
  assert.equal(resolvePathTemplate(WEB_API_ROUTES.taskEvidence, { id: 't#1' }), '/api/v1/tasks/t%231/evidence');

  for (const literal of new Set(Object.values(WEB_API_PATHS))) {
    assert.ok(apiSource.includes(`'${literal}'`), `literal '${literal}' present verbatim in api.js source`);
  }
});

test('index.html is CSP-friendly (no inline scripts, no external http(s) references) and static files are served whitelist-safe', async () => {
  const html = fs.readFileSync(path.join(webRoot, 'index.html'), 'utf8');
  assert.ok(!/<script(?![^>]*\bsrc=)[^>]*>/i.test(html));
  assert.ok(!html.includes('http://') && !html.includes('https://'), 'no external http(s) resources in HTML');
  assert.ok(html.includes('name="referrer" content="no-referrer"'));
  assert.ok(html.includes('name="viewport"'));

  // Static whitelist in @wb/web-server allows nested /src/.../*.js and rejects dotfiles.
  const authSource = fs.readFileSync(path.join(repoRoot, 'packages/web-server/src/auth.ts'), 'utf8');
  assert.ok(authSource.includes("decoded.startsWith('/src/') && decoded.endsWith('.js')"));
  assert.ok(authSource.includes('seg.startsWith(\'.\')'));
});
