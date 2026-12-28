import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { createInitialState, reducer } from '../src/reducer.js';
import { createApiClient, WEB_API_PATHS, extractFragmentToken, ApiError } from '../src/api.js';

const here = path.dirname(fileURLToPath(import.meta.url));
const webRoot = path.resolve(here, '..');
const repoRoot = path.resolve(webRoot, '..', '..');

function deepFreeze(obj) {
  if (obj && typeof obj === 'object') {
    Object.freeze(obj);
    for (const v of Object.values(obj)) deepFreeze(v);
  }
  return obj;
}

test('WEB_API_PATHS literals match WEB_API_ROUTES M2 subset paths in control/core.ts', () => {
  const coreSource = fs.readFileSync(path.join(repoRoot, 'packages/contracts/src/control/core.ts'), 'utf8');
  const apiSource = fs.readFileSync(path.join(webRoot, 'src/api.js'), 'utf8');

  const subsetKeys = ['exchange', 'gates', 'gateResolve', 'tasks'];
  const expectedPaths = [];
  for (const key of subsetKeys) {
    const re = new RegExp(`\\b${key}:\\s*'([A-Z]+\\s+[^']+)'`);
    const m = coreSource.match(re);
    assert.ok(m, `WEB_API_ROUTES entry ${key} found in control/core.ts`);
    const pathPart = m[1].slice(m[1].indexOf(' ') + 1);
    expectedPaths.push(pathPart);
    assert.equal(WEB_API_PATHS[key], pathPart, `${key} path matches contract literal`);
    assert.ok(apiSource.includes(`'${pathPart}'`), `path literal '${pathPart}' written directly in api.js`);
  }
  assert.deepEqual(Object.values(WEB_API_PATHS).slice().sort(), expectedPaths.slice().sort());
  assert.ok(!Object.values(WEB_API_PATHS).includes('/api/gates'));
  assert.ok(!apiSource.includes("'/api/gates'"));
});

test('reducer handles session exchange, tabs, gate updates and 409 conflict without mutating frozen input', () => {
  const s0 = deepFreeze(createInitialState());
  assert.equal(s0.session.status, 'unpaired');

  const s1 = reducer(s0, { type: 'session/exchange_ok', csrfToken: 'csrf-1', principalId: 'p1', scopes: ['task:read', 'gate:resolve'] });
  assert.equal(s1.session.status, 'ready');
  assert.equal(s1.session.csrfToken, 'csrf-1');

  const gates = [{ id: 'g1', status: 'open', title: 'Deploy' }, { id: 'g2', status: 'open', title: 'Push' }];
  const s2 = deepFreeze(reducer(s1, { type: 'gates/load_ok', gates }));
  assert.equal(s2.gates.length, 2);

  const s3 = reducer(s2, { type: 'tab/set', tab: 'tasks' });
  assert.equal(s3.activeTab, 'tasks');

  const s4 = reducer(s2, { type: 'gate/resolve_start', gateId: 'g1' });
  assert.equal(s4.pendingGateIds.g1, true);
  assert.equal(s2.pendingGateIds.g1, undefined);

  const s5 = reducer(s4, { type: 'gate/resolve_ok', gateId: 'g1', result: { status: 'resolved' } });
  assert.equal(s5.pendingGateIds.g1, undefined);
  assert.equal(s5.gates.find((g) => g.id === 'g1').status, 'resolved');
  assert.equal(s5.gates.find((g) => g.id === 'g2').status, 'open');

  const s6 = reducer(s4, { type: 'gate/resolve_conflict', gateId: 'g1' });
  assert.equal(s6.needsGateRefresh, true);
  assert.equal(s6.pendingGateIds.g1, undefined);
  assert.match(s6.lastActionMessage, /已被其他端处理/);

  const s7 = reducer(s0, { type: 'session/exchange_error' });
  assert.equal(s7.session.status, 'error');
  assert.match(s7.session.error, /已过期|无效/);
});

test('api.js mock fetch attaches credentials, CSRF, Idempotency-Key and never actorPrincipalId', async () => {
  const calls = [];
  const fakeFetch = async (url, init) => {
    calls.push({ url, init });
    return new Response(JSON.stringify({ ok: true }), { status: 200, headers: { 'Content-Type': 'application/json' } });
  };
  const client = createApiClient({ fetchImpl: fakeFetch, getCsrfToken: () => 'csrf-secret-value', baseUrl: '' });

  await client.resolveGate('g 1/2', 'approve', { note: 'ok', idempotencyKey: 'idem-fixed-12345' });
  assert.equal(calls.length, 1);
  const c0 = calls[0];
  assert.equal(c0.url, '/api/v1/gates/g%201%2F2/resolve');
  assert.equal(c0.init.method, 'POST');
  assert.equal(c0.init.credentials, 'same-origin');
  assert.equal(c0.init.headers['X-CSRF-Token'], 'csrf-secret-value');
  assert.equal(c0.init.headers['Idempotency-Key'], 'idem-fixed-12345');
  assert.equal(c0.init.headers['Content-Type'], 'application/json');
  const body = JSON.parse(c0.init.body);
  assert.equal(body.choice, 'approve');
  assert.equal(body.note, 'ok');
  assert.equal('actorPrincipalId' in body, false);

  await client.resolveGate('g1', 'reject');
  assert.ok(calls[1].init.headers['Idempotency-Key'].length >= 8);

  await client.exchange('one-time-token');
  assert.equal(calls[2].url, '/api/v1/session/exchange');
  assert.equal(calls[2].init.method, 'POST');
  assert.deepEqual(JSON.parse(calls[2].init.body), { token: 'one-time-token' });
  assert.equal(calls[2].init.headers['X-CSRF-Token'], undefined);

  const failFetch = async () => new Response(JSON.stringify({ error: { code: 'GATE_ALREADY_RESOLVED', message: 'already resolved' } }), { status: 409 });
  const failClient = createApiClient({ fetchImpl: failFetch, getCsrfToken: () => 'csrf' });
  await assert.rejects(() => failClient.resolveGate('g1', 'approve'), (err) => {
    assert.ok(err instanceof ApiError);
    assert.equal(err.status, 409);
    assert.equal(err.code, 'GATE_ALREADY_RESOLVED');
    return true;
  });
});

test('extractFragmentToken parses #t= tokens and client sources pass node --check with zero node:/framework imports', () => {
  assert.equal(extractFragmentToken('#t=abc_123'), 'abc_123');
  assert.equal(extractFragmentToken('#x=1&t=tok%2B2'), 'tok+2');
  assert.equal(extractFragmentToken(''), null);
  assert.equal(extractFragmentToken('#other=9'), null);

  const srcDir = path.join(webRoot, 'src');
  const jsFiles = fs.readdirSync(srcDir).filter((f) => f.endsWith('.js'));
  assert.ok(jsFiles.length >= 3);
  for (const f of jsFiles) {
    const abs = path.join(srcDir, f);
    const src = fs.readFileSync(abs, 'utf8');
    assert.ok(!/from\s+['"]node:/.test(src), `${f} must not import node:*`);
    assert.ok(!/import\s*\(\s*['"]node:/.test(src), `${f} must not dynamic import node:*`);
    assert.ok(!/from\s+['"](?:react|vite)/.test(src), `${f} must not reference React/Vite`);
    const check = spawnSync(process.execPath, ['--check', abs], { encoding: 'utf8' });
    assert.equal(check.status, 0, `node --check failed for ${f}: ${check.stderr}`);
  }
  const html = fs.readFileSync(path.join(webRoot, 'index.html'), 'utf8');
  assert.ok(html.includes('<script type="module" src="/src/main.js"></script>'));
  assert.ok(!/<script(?![^>]*\bsrc=)[^>]*>/i.test(html), 'index.html must not contain inline scripts');
});
