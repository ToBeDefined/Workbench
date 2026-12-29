import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { createInitialState, reducer, selectFilteredGates, selectFilteredTasks } from '../src/reducer.js';
import { createApiClient, WEB_API_PATHS, WEB_API_ROUTES, extractFragmentToken, ApiError } from '../src/api.js';
import { buildGatesView, isHighRiskGate } from '../src/views/gates.js';
import { buildNewTaskView, buildCreateTaskPayload } from '../src/views/new-task.js';
import { buildTaskDetailView } from '../src/views/task-detail.js';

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

test('WEB_API_PATHS covers all 7 WEB_API_ROUTES path literals and retains M2 subset', () => {
  const coreSource = fs.readFileSync(path.join(repoRoot, 'packages/contracts/src/control/core.ts'), 'utf8');
  const apiSource = fs.readFileSync(path.join(webRoot, 'src/api.js'), 'utf8');

  const expectedPaths = [];
  const re = /\b(exchange|gates|gateResolve|tasks|taskCreate|taskEvidence|events):\s*'([A-Z]+\s+[^']+)'/g;
  for (const m of coreSource.matchAll(re)) {
    const pathPart = m[2].slice(m[2].indexOf(' ') + 1);
    expectedPaths.push(pathPart);
    assert.equal(WEB_API_PATHS[m[1]], pathPart, `${m[1]} path matches contract literal`);
    assert.ok(apiSource.includes(`'${pathPart}'`), `path literal '${pathPart}' written directly in api.js`);
  }
  assert.equal(expectedPaths.length, 7);
  assert.deepEqual(Object.values(WEB_API_PATHS).slice().sort(), expectedPaths.slice().sort());
  assert.equal(WEB_API_ROUTES, WEB_API_PATHS);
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
  assert.equal(reducer(s2, { type: 'tab/set', tab: 'new-task' }).activeTab, 'new-task');
  assert.equal(reducer(s2, { type: 'tab/set', tab: 'bogus' }).activeTab, 'gates');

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

test('SSE reducer dedupes duplicate eventId / lastEventId under out-of-order delivery and applies gate_resolved', () => {
  let s = createInitialState();
  s = reducer(s, {
    type: 'gates/load_ok',
    gates: [
      { id: 'g1', title: 'Force push', status: 'open', riskLevel: 'high' },
      { id: 'g2', title: 'Run tests', status: 'open', riskLevel: 'low' },
    ],
  });

  // Out-of-order: event e2 arrives before e1.
  s = reducer(s, {
    type: 'sse/event',
    eventId: 'e2',
    data: { type: 'gate_resolved', gateId: 'g2', status: 'approved' },
  });
  assert.equal(s.gates.find((g) => g.id === 'g2').status, 'approved');
  assert.equal(s.notifications.length, 1);

  // Duplicate via lastEventId (no eventId field) must be ignored.
  const dupByLast = reducer(s, {
    type: 'sse/event',
    lastEventId: 'e2',
    data: { type: 'gate_resolved', gateId: 'g2', status: 'approved' },
  });
  assert.equal(dupByLast, s, 'duplicate lastEventId returns same state reference');

  s = reducer(s, {
    type: 'sse/event',
    eventId: 'e1',
    data: { type: 'gate_resolved', gateId: 'g1' },
  });
  assert.equal(s.gates.find((g) => g.id === 'g1').status, 'resolved');
  assert.equal(s.notifications.length, 2);

  // Exact duplicate eventId does not append another notification or re-mutate gate list.
  const dup = reducer(s, {
    type: 'sse/event',
    eventId: 'e1',
    data: { type: 'gate_resolved', gateId: 'g1', status: 'open' },
  });
  assert.equal(dup, s);
  assert.equal(s.gates.find((g) => g.id === 'g1').status, 'resolved');
  assert.equal(s.notifications.length, 2);

  s = reducer(s, { type: 'sse/status', status: 'reconnecting' });
  assert.equal(s.sse.status, 'reconnecting');
  assert.equal(s.sse.lastEventId, 'e1');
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

  await client.resolveGate('g1', { choice: 'reject', actorPrincipalId: 'spoof-attempt' });
  assert.ok(calls[1].init.headers['Idempotency-Key'].length >= 8);
  assert.equal('actorPrincipalId' in JSON.parse(calls[1].init.body), false);

  await client.exchange('one-time-token');
  assert.equal(calls[2].url, '/api/v1/session/exchange');
  assert.equal(calls[2].init.method, 'POST');
  assert.deepEqual(JSON.parse(calls[2].init.body), { token: 'one-time-token' });
  assert.equal(calls[2].init.headers['X-CSRF-Token'], undefined);

  await client.createTask({ goal: '验证构建', actorPrincipalId: 'bad' });
  assert.equal(calls[3].url, '/api/v1/tasks');
  assert.equal(calls[3].init.method, 'POST');
  assert.ok(calls[3].init.headers['X-CSRF-Token']);
  assert.ok(calls[3].init.headers['Idempotency-Key']);
  assert.equal('actorPrincipalId' in JSON.parse(calls[3].init.body), false);

  await client.getTaskEvidence('task/1');
  assert.equal(calls[4].url, '/api/v1/tasks/task%2F1/evidence');
  assert.equal(calls[4].init.method, 'GET');
  assert.equal(calls[4].init.credentials, 'same-origin');

  const failFetch = async () => new Response(JSON.stringify({ error: { code: 'GATE_ALREADY_RESOLVED', message: 'already resolved' } }), { status: 409 });
  const failClient = createApiClient({ fetchImpl: failFetch, getCsrfToken: () => 'csrf' });
  await assert.rejects(() => failClient.resolveGate('g1', 'approve'), (err) => {
    assert.ok(err instanceof ApiError);
    assert.equal(err.status, 409);
    assert.equal(err.code, 'GATE_ALREADY_RESOLVED');
    return true;
  });

  // RFC7807 problem+json parsing.
  const rfcFetch = async () => new Response(JSON.stringify({ type: 'about:blank', title: 'Forbidden', detail: 'step-up required', status: 403, code: 'STEP_UP_REQUIRED' }), {
    status: 403,
    headers: { 'Content-Type': 'application/problem+json' },
  });
  const rfcClient = createApiClient({ fetchImpl: rfcFetch });
  await assert.rejects(() => rfcClient.listTasks(), (err) => {
    assert.ok(err instanceof ApiError);
    assert.equal(err.status, 403);
    assert.equal(err.message, 'step-up required');
    return true;
  });
});

test('view selectors, high-risk confirmation gating, evidence src safety and create-task payload', () => {
  let s = createInitialState();
  s = reducer(s, {
    type: 'gates/load_ok',
    gates: [
      { id: 'g-high', title: 'Force push main', status: 'open', riskLevel: 'high' },
      { id: 'g-low', title: 'Run unit tests', status: 'open', riskClass: 'low' },
      { id: 'g-done', title: 'Old deploy', status: 'resolved', riskClass: 'medium' },
    ],
  });
  assert.equal(isHighRiskGate(s.gates[0]), true);
  assert.equal(isHighRiskGate(s.gates[1]), false);

  s = reducer(s, { type: 'gates/filter', filter: 'high' });
  assert.deepEqual(selectFilteredGates(s).map((g) => g.id), ['g-high']);

  // High-risk card requires non-empty note before confirm button is enabled.
  const vnodeEmptyNote = buildGatesView(s, { gateNotes: {} });
  const highCard = vnodeEmptyNote.children[1].children[0];
  const confirmBox = highCard.children.find((c) => c.attrs && c.attrs['data-role'] === 'high-risk-confirm');
  assert.ok(confirmBox, 'high-risk gate renders explicit confirmation section');
  const confirmBtn = confirmBox.children[2].children.find((c) => c.attrs['data-action'] === 'confirm-approve-gate');
  assert.equal(confirmBtn.attrs.disabled, true);

  const vnodeWithNote = buildGatesView(s, { gateNotes: { 'g-high': '已核对分支与备份' } });
  const confirmBtn2 = vnodeWithNote.children[1].children[0].children
    .find((c) => c.attrs && c.attrs['data-role'] === 'high-risk-confirm').children[2].children[0];
  assert.equal(confirmBtn2.attrs.disabled, false);

  // Normal gate has one-click approve without confirmation box.
  s = reducer(s, { type: 'gates/filter', filter: 'all' });
  const allVnode = buildGatesView(s, {});
  const lowCard = allVnode.children[1].children.find((c) => c.attrs['data-gate-id'] === 'g-low');
  assert.equal(lowCard.children.some((c) => c.attrs && c.attrs['data-role'] === 'high-risk-confirm'), false);

  // Task filter + new task payload + evidence URL safety.
  let ts = reducer(s, { type: 'tasks/load_ok', tasks: [{ id: 't1', goal: 'iOS build', status: 'running' }, { id: 't2', goal: 'Android lint', status: 'completed' }] });
  ts = reducer(ts, { type: 'tasks/filter', status: 'running', query: 'ios' });
  assert.deepEqual(selectFilteredTasks(ts).map((t) => t.id), ['t1']);

  const payload = buildCreateTaskPayload({ goal: '  构建并验证  ', projectRef: 'proj-ios', maxCostUsd: '5', maxTurns: '20' });
  assert.deepEqual(payload, { goal: '构建并验证', cwdRef: 'proj-ios', maxCostUsd: 5, maxTurns: 20 });
  assert.throws(() => buildCreateTaskPayload({ goal: '   ' }), /不能为空/);
  const newTaskV = buildNewTaskView(reducer(s, { type: 'new_task/update', field: 'goal', value: 'hello' }));
  assert.ok(newTaskV.children[0]);

  ts = reducer(ts, { type: 'task/detail_ok', task: { id: 't1', status: 'running' }, evidence: [{ id: 'ev1', kind: 'screenshot', imageUrl: '/api/v1/evidence/1.png', title: 'boot' }, { id: 'ev2', kind: 'screenshot', imageUrl: 'https://evil.invalid/x.png' }] });
  const dv = buildTaskDetailView(ts);
  const evList = dv.children.find((c) => c.className === 'card-list evidence-list');
  assert.equal(evList.children.length, 2);
  const firstImgs = evList.children[0].children.filter((c) => c.tag === 'img');
  const secondImgs = evList.children[1].children.filter((c) => c.tag === 'img');
  assert.equal(firstImgs.length, 1);
  assert.equal(secondImgs.length, 0, 'external tracking image URL must not be rendered as img');
});

test('extractFragmentToken parses #t= tokens and all client modules pass node --check & DOM-free import', async () => {
  assert.equal(extractFragmentToken('#t=abc_123'), 'abc_123');
  assert.equal(extractFragmentToken('#x=1&t=tok%2B2'), 'tok+2');
  assert.equal(extractFragmentToken(''), null);
  assert.equal(extractFragmentToken('#other=9'), null);

  const srcDir = path.join(webRoot, 'src');
  const jsFiles = [
    ...fs.readdirSync(srcDir).filter((f) => f.endsWith('.js')).map((f) => path.join(srcDir, f)),
    ...fs.readdirSync(path.join(srcDir, 'views')).filter((f) => f.endsWith('.js')).map((f) => path.join(srcDir, 'views', f)),
  ];
  assert.ok(jsFiles.length >= 8);
  for (const abs of jsFiles) {
    const src = fs.readFileSync(abs, 'utf8');
    assert.ok(!/from\s+['"]node:/.test(src), `${abs} must not import node:*`);
    assert.ok(!/import\s*\(\s*['"]node:/.test(src), `${abs} must not dynamic import node:*`);
    assert.ok(!/from\s+['"](?:react|vite)/.test(src), `${abs} must not reference React/Vite`);
    const check = spawnSync(process.execPath, ['--check', abs], { encoding: 'utf8' });
    assert.equal(check.status, 0, `node --check failed for ${abs}: ${check.stderr}`);
    if (!abs.endsWith('main.js')) {
      await import(abs); // views, reducer, api, sse must import cleanly with no DOM globals
    }
  }

  const html = fs.readFileSync(path.join(webRoot, 'index.html'), 'utf8');
  assert.ok(html.includes('<script type="module" src="/src/main.js"></script>'));
  assert.ok(!/<script(?![^>]*\bsrc=)[^>]*>/i.test(html), 'index.html must not contain inline scripts');
});
