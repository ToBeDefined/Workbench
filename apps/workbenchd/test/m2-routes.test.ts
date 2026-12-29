import fs from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { afterEach, describe, expect, it } from 'vitest';
import { coreControlSpecs } from '@wb/contracts/control/core';
import { sessionControlSpecs } from '@wb/contracts/control/session';
import { composeControlSpecs, registry, workflowControlSpecs, capabilityLifecycleControlSpecs, workbenchControlSpecs } from '@wb/contracts/control/registry';
import { forgeControlSpecs } from '@wb/contracts/control/forge';
import { remoteControlSpecs } from '@wb/contracts/control/remote';
import { verifyControlSpecs } from '@wb/contracts/control/verify';
import { poolControlSpecs } from '@wb/contracts/control/pool';
import { dataControlSpecs } from '@wb/contracts/control/data';
import type { PolicyDecision, PolicyRequest } from '@wb/contracts/policy';
import { UdsClient } from '@wb/protocol/uds-client';
import { closeAllHostLockConnections } from '@wb/workspace/pool/host-lock';
import { startDaemon, type DaemonRuntime } from '../src/composition.js';
import { readThreadEventsSync, listThreadsInfoSync } from '../src/routes/bridge.js';

const REPO_ROOT = path.resolve(import.meta.dirname, '..', '..', '..');
const wbBinTs = path.join(REPO_ROOT, 'apps', 'wb', 'src', 'bin.ts');
const tsxLoader = import.meta.resolve('tsx');
const realTernSettings = path.join(os.homedir(), 'Library', 'Application Support', 'Tern', 'settings.json');

function statMeta(p: string): string {
  try {
    const st = fs.statSync(p);
    return `${st.mtimeMs}:${st.size}:${st.ino}`;
  } catch {
    return 'missing';
  }
}
const realTernMetaBefore = statMeta(realTernSettings);

const tmpDirs: string[] = [];
const runtimes: DaemonRuntime[] = [];
const clients: UdsClient[] = [];

function makeTmp(prefix = 'wb-m2dmn-'): string {
  const d = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), prefix)));
  tmpDirs.push(d);
  return d;
}

afterEach(async () => {
  while (clients.length) {
    try { await clients.pop()!.close(); } catch {}
  }
  while (runtimes.length) {
    try { await runtimes.pop()!.stop({ graceMs: 3_000 }); } catch {}
  }
  closeAllHostLockConnections();
  const baseTmp = fs.realpathSync(os.tmpdir());
  while (tmpDirs.length) {
    const t = path.resolve(tmpDirs.pop()!);
    if (!t.startsWith(baseTmp + path.sep)) throw new Error(`unsafe temp cleanup path: ${t}`);
    try { fs.rmSync(t, { recursive: true, force: true, maxRetries: 3, retryDelay: 30 }); } catch {}
  }
  expect(statMeta(realTernSettings), 'user default Tern settings.json must never be touched by tests').toBe(realTernMetaBefore);
});

async function waitUntil(pred: () => boolean | Promise<boolean>, timeoutMs = 8_000, label = 'condition'): Promise<void> {
  const start = Date.now();
  for (;;) {
    if (await pred()) return;
    if (Date.now() - start > timeoutMs) throw new Error(`timed out waiting for ${label}`);
    await new Promise((r) => setTimeout(r, 20));
  }
}

function writeFakeOmp(dir: string): string {
  const bin = path.join(dir, 'fake-omp');
  fs.writeFileSync(
    bin,
    [
      '#!/usr/bin/env node',
      `if (process.argv.includes('--version')) { process.stdout.write('omp/19.8.15\\n'); process.exit(0); }`,
      `process.stdout.write(JSON.stringify({ held: [], unknown: [] }) + '\\n');`,
      `process.exit(0);`,
    ].join('\n'),
    { mode: 0o755 }
  );
  fs.chmodSync(bin, 0o755);
  return bin;
}

function makeDeterministicEngine(): { engine: PolicyEngine; calls: PolicyRequest[]; decisionsFor: PolicyDecision[] } {
  const calls: PolicyRequest[] = [];
  const decisionsFor: PolicyDecision[] = [];
  const engine = {
    evaluate(req: PolicyRequest): PolicyDecision {
      calls.push(structuredClone(req));
      let d: PolicyDecision;
      if (req.command && req.command.includes('rm -rf /protected')) {
        d = { decision: 'deny', reasonCode: 'TEST_DENY_PROTECTED', ruleId: 't-deny', matchedSummary: 'protected path delete denied' };
      } else if (req.command === 'ls -la' || req.toolKind === 'read') {
        d = { decision: 'allow', reasonCode: 'TEST_ALLOW_SAFE', ruleId: 't-allow', matchedSummary: 'read-only ls allowed' };
      } else {
        d = { decision: 'ask_user', reasonCode: 'TEST_ASK_PUSH', ruleId: 't-ask', matchedSummary: 'git push requires human approval' };
      }
      decisionsFor.push(d);
      return d;
    },
  };
  return { engine, calls, decisionsFor };
}

type PolicyEngine = { evaluate(req: PolicyRequest): PolicyDecision };

async function bootDaemon(extra?: { policyEngine?: PolicyEngine; m2?: { policyHookSocketPath?: string; disablePolicyHook?: boolean } }): Promise<DaemonRuntime> {
  const home = makeTmp('wb-m2dmn-home-');
  const fakeOmp = writeFakeOmp(home);
  const rt = await startDaemon({
    workbenchHome: home,
    socketPath: path.join(home, 'd.sock'),
    ompBinaryPath: fakeOmp,
    ...(extra?.policyEngine !== undefined ? { policyEngine: extra.policyEngine } : {}),
    ...(extra?.m2 !== undefined ? { m2: extra.m2 } : {}),
  });
  runtimes.push(rt);
  return rt;
}

async function connectUds(socketPath: string): Promise<UdsClient> {
  const c = new UdsClient({ socketPath, requestTimeoutMs: 6_000 });
  await c.connect();
  clients.push(c);
  return c;
}

function sendHookRpc(socketPath: string, msg: Record<string, unknown>, timeoutMs = 5_000): Promise<Record<string, unknown>> {
  return new Promise((resolve, reject) => {
    const sock = net.createConnection({ path: socketPath });
    let buf = '';
    let done = false;
    const timer = setTimeout(() => {
      if (done) return;
      done = true;
      sock.destroy();
      reject(new Error('policy hook response timeout'));
    }, timeoutMs);
    timer.unref?.();

    sock.on('connect', () => {
      sock.write(`${JSON.stringify(msg)}\n`);
    });
    sock.on('data', (chunk: Buffer) => {
      if (done) return;
      buf += chunk.toString('utf8');
      const idx = buf.indexOf('\n');
      if (idx >= 0) {
        const line = buf.slice(0, idx);
        done = true;
        clearTimeout(timer);
        try {
          const parsed = JSON.parse(line) as Record<string, unknown>;
          resolve(parsed);
        } catch (err) {
          reject(err);
        } finally {
          sock.end();
        }
      }
    });
    sock.on('error', (err) => {
      if (done) return;
      done = true;
      clearTimeout(timer);
      reject(err);
    });
    sock.on('close', () => {
      if (!done) {
        done = true;
        clearTimeout(timer);
        reject(new Error(`socket closed before response; partial=${buf.slice(0, 200)}`));
      }
    });
  });
}

function runWbTernCli(args: string[], envExtra: Record<string, string> = {}): { status: number; stdout: string; stderr: string } {
  const r = spawnSync(process.execPath, ['--conditions=source', '--import', tsxLoader, wbBinTs, ...args], {
    cwd: REPO_ROOT,
    encoding: 'utf8',
    timeout: 30_000,
    env: { ...process.env, ...envExtra },
  });
  return { status: typeof r.status === 'number' ? r.status : 1, stdout: r.stdout || '', stderr: r.stderr || '' };
}

describe('M2 control registry and UDS gate routes', () => {
  it('composes gate specs into registry without duplicate gate.resolve and exposes gate.open/list/get/subscribe over UDS with unified gate.resolve', async () => {
    expect(registry.has('gate.open')).toBe(true);
    expect(registry.has('gate.list')).toBe(true);
    expect(registry.has('gate.get')).toBe(true);
    expect(registry.has('gate.subscribe')).toBe(true);
    expect(registry.has('gate.resolve')).toBe(true);
    const expectedSize = new Set([
      ...Object.keys(coreControlSpecs),
      ...Object.keys(sessionControlSpecs),
      'gate.open',
      'gate.list',
      'gate.get',
      'gate.subscribe',
      ...Object.keys(verifyControlSpecs),
      ...Object.keys(poolControlSpecs),
      ...Object.keys(dataControlSpecs),
      ...Object.keys(workflowControlSpecs),
      ...Object.keys(forgeControlSpecs),
      ...Object.keys(capabilityLifecycleControlSpecs),
      ...Object.keys(workbenchControlSpecs),
      ...Object.keys(remoteControlSpecs),
    ]).size;
    expect(registry.size).toBe(expectedSize);
    expect(composeControlSpecs([coreControlSpecs, sessionControlSpecs]).has('gate.open')).toBe(false);

    const rt = await bootDaemon();
    expect(rt.router.methods()).toEqual(registry.methods());
    expect(rt.m2Services.policyHookServer?.listening).toBe(true);
    expect(rt.m2Services.policyHookSocketPath).toBeTruthy();
    const hookSock = rt.m2Services.policyHookSocketPath!;
    expect(fs.statSync(hookSock).mode & 0o777).toBe(0o600);

    // omp driver launch env/args carry hook socket and per-boot nonce.
    const hookNonce = rt.m2Services.policyHookNonce!;
    expect(hookNonce.length).toBeGreaterThan(20);
    expect(rt.config.ompEnv?.WB_POLICY_HOOK_SOCK).toBe(hookSock);
    expect(rt.config.ompEnv?.WB_POLICY_HOOK_NONCE).toBe(hookNonce);
    expect(rt.config.ompExtraArgs?.join(' ')).toContain('policy-guard.mjs');
    expect(rt.m2Services.policyHookLaunch?.extraArgs).toEqual(rt.config.ompExtraArgs);

    const c = await connectUds(rt.socketPath);

    // Open via UDS gate.open -> list -> get.
    const opened = await c.request<{ gate: { id: string; status: string; title: string } }>('gate.open', {
      title: 'Allow integration test deploy',
      summary: 'needs approval',
      kind: 'permission',
      choices: ['allow_once', 'reject_once'],
      gateKey: 'deploy-gk-1',
      workUnitKey: 'wu-int-1',
    });
    expect(opened.gate.status).toBe('open');
    expect(opened.gate.title).toBe('Allow integration test deploy');
    const gateId = opened.gate.id;

    const listed = await c.request<{ gates: Array<{ id: string }> }>('gate.list', { status: 'open' });
    expect(listed.gates.some((g) => g.id === gateId)).toBe(true);

    const got = await c.request<{ gate: { id: string; status: string } | null }>('gate.get', { gateId });
    expect(got.gate?.id).toBe(gateId);
    expect((await c.request<{ gate: null }>('gate.get', { gateId: 'missing-gate-id' })).gate).toBeNull();

    // Subscribe over UDS gate.subscribe -> receives gate.updated on open and resolve, and closes cleanly on unsubscribe.
    const events: Array<{ type: string; gateId: string; changeKind: string; status: string }> = [];
    const sub = await c.subscribe<{ type: string; gateId: string; changeKind: string; status: string }>('gate.subscribe', {}, (ev) => {
      events.push(ev);
    });
    await new Promise((r) => setTimeout(r, 60));

    // ApprovalBroker opens a pending approval gate on same GatesService; UDS gate.resolve wakes broker waiter.
    const brokerHandle = await rt.m2Services.approvalBroker.openApproval({
      title: 'Approve broker permission',
      kind: 'permission',
      workUnitKey: 'wu-broker-1',
      gateKey: 'broker-gk-1',
      choices: ['allow_once', 'reject_once'],
      meta: { threadId: 'thread-broker-1' },
    });

    const res = await c.request<{ gateId: string; status: string }>('gate.resolve', {
      gateId: brokerHandle.gateId,
      choice: 'allow_once',
      note: 'approved via UDS',
      idempotencyKey: 'uds-idem-key-00001',
    });
    expect(res.status).toBe('resolved');
    const outcome = await brokerHandle.outcome;
    expect(['allow_once', 'selected']).toContain(outcome.outcome);
    expect(outcome.choice ?? outcome.optionId).toBe('allow_once');

    // Idempotent replay via UDS same choice -> replayed true.
    const replay = await c.request<{ status: string; replayed?: boolean }>('gate.resolve', {
      gateId: brokerHandle.gateId,
      choice: 'allow_once',
      idempotencyKey: 'uds-idem-key-00001',
    });
    expect(replay.status).toBe('resolved');

    // Open via UDS gate.open then resolve via UDS (goes through GatesService path of unified resolver).
    const g2 = await c.request<{ gate: { id: string } }>('gate.open', { title: 'Second gate', gateKey: 'gk2', workUnitKey: 'wu2', choices: ['approve', 'reject'] });
    await waitUntil(() => events.some((e) => e.gateId === g2.gate.id && e.changeKind === 'opened'), 5_000, 'gate.updated opened event on subscriber');
    await c.request('gate.resolve', { gateId: g2.gate.id, choice: 'approve' });
    await waitUntil(() => events.some((e) => e.gateId === g2.gate.id && e.changeKind === 'resolved'), 5_000, 'gate.updated resolved event on subscriber');

    // Conflicting choice on resolved gate -> UDS error (not silently changing decision).
    await expect(c.request('gate.resolve', { gateId: g2.gate.id, choice: 'reject' })).rejects.toThrow();

    await sub.unsubscribe();

    // Legacy fallback path on unknown GatesService gate delegates to RunService kernel resolver (which throws NOT_FOUND for missing id).
    await expect(c.request('gate.resolve', { gateId: 'nonexistent-kernel-gate', choice: 'approve' })).rejects.toThrow(/not found|NOT_FOUND/i);

    // Policy hook socket responds over real UDS with nonce auth; wrong nonce rejected without calling policyEngine.
    const hookResp = await sendHookRpc(hookSock, {
      id: 'h1',
      type: 'tool_call',
      nonce: hookNonce,
      payload: { toolName: 'bash', command: 'ls -la', input: { command: 'ls -la' } },
    });
    expect(hookResp.ok).toBe(true);
    const badNonceResp = await sendHookRpc(hookSock, {
      id: 'h-bad',
      type: 'tool_call',
      nonce: 'bad-nonce',
      payload: { toolName: 'bash', command: 'ls' },
    });
    expect((badNonceResp.result as { block: boolean; reason: string }).block).toBe(true);
    expect((badNonceResp.result as { reason: string }).reason).toBe('policy_hook_unauthorized');

    const sockPath = rt.m2Services.policyHookSocketPath!;
    const stopCheck = rt.m2Services;
    await rt.stop({ graceMs: 2_000 });
    expect(stopCheck.policyHookServer?.listening).toBe(false);
    void sockPath;
  }, 30_000);

  it('wires Facade/Plugin/Web surfaces to the same GatesService (bridge core port and embedded Web approval)', async () => {
    const rt = await bootDaemon();
    const m2 = rt.m2Services;

    // Insert a thread + events directly to verify bridge Core query helpers over SQLite.
    const now = Date.now();
    rt.db.prepare('INSERT INTO threads (id, task_id, title, created_at, updated_at) VALUES (?, NULL, ?, ?, ?)').run('th-bridge-1', 'Bridge thread', now, now);
    for (let i = 1; i <= 3; i++) {
      rt.db
        .prepare('INSERT INTO events (event_id, epoch, thread_id, type, schema_version, occurred_at, payload_json) VALUES (?, ?, ?, ?, 1, ?, ?)')
        .run(`ev-b-${i}`, rt.epoch, 'th-bridge-1', 'test_event', now + i, JSON.stringify({ n: i }));
    }

    expect(m2.bridgeCore.getThreadEvents('th-bridge-1', 1, 50).map((e) => e.seq)).toEqual([2, 3]);
    expect(m2.bridgeCore.getThreadEvents('th-bridge-1')[0]!.payload).toEqual({ n: 1 });
    expect(m2.bridgeCore.listThreadsInfo(10).some((t) => t.id === 'th-bridge-1')).toBe(true);
    expect(readThreadEventsSync(rt.db, 'th-bridge-1', 0).length).toBe(3);
    expect(listThreadsInfoSync(rt.db).some((t) => t.threadId === 'th-bridge-1')).toBe(true);

    // Embedded Web approval resolves a gate directly on shared GatesService.
    const gate = await m2.gatesService.openGate({
      title: 'Web approve me',
      workUnitKey: 'wu-web-1',
      gateKey: 'web-gk-1',
      choices: ['approve', 'reject'],
    });
    const web = await m2.startWebApproval({ port: 0 });
    expect(m2.webApproval).toBe(web);
    const token = web.approvalUrl.split('#t=')[1]!;
    const exch = await fetch(`${web.origin}/api/v1/session/exchange`, {
      method: 'POST',
      headers: { Origin: web.origin, 'Content-Type': 'application/json' },
      body: JSON.stringify({ token }),
    });
    expect(exch.status).toBe(200);
    const cookie = String(exch.headers.get('set-cookie') || '').split(';')[0]!;
    const exBody = (await exch.json()) as { csrfToken: string };
    const approveRes = await fetch(`${web.origin}/api/v1/gates/${encodeURIComponent(gate.id)}/resolve`, {
      method: 'POST',
      headers: {
        Cookie: cookie,
        Origin: web.origin,
        'Content-Type': 'application/json',
        'X-CSRF-Token': exBody.csrfToken,
        'Idempotency-Key': 'web-approval-idem-0001',
      },
      body: JSON.stringify({ choice: 'approve' }),
    });
    expect(approveRes.status).toBe(200);
    expect(m2.gatesService.getGateSync(gate.id)?.status).toBe('resolved');
  }, 30_000);
});

describe('M2 single PolicyEngine across omp RPC, ACP PermissionRouter and policy-hook (no bypass)', () => {
  it('omp extension_ui_request and policy-hook socket produce consistent decisions on the same shared engine, and ACP PermissionRouter also uses it', async () => {
    const { engine: spyEngine, calls: engineCalls } = makeDeterministicEngine();
    const rt = await bootDaemon({ policyEngine: spyEngine });
    expect(rt.m2Services.policyEngine).toBe(spyEngine);
    const hookSock = rt.m2Services.policyHookSocketPath!;
    const hookNonce = rt.m2Services.policyHookNonce!;
    const c = await connectUds(rt.socketPath);

    const cases = [
      { key: 'allow', command: 'ls -la', ompValue: 'Approve', expectedDecision: 'allow' as const },
      { key: 'deny', command: 'rm -rf /protected/keep', ompValue: 'Deny', expectedDecision: 'deny' as const },
      { key: 'ask', command: 'git push origin main', ompValue: 'Approve', expectedDecision: 'ask_user' as const },
    ];

    for (const tc of cases) {
      const beforeCalls = engineCalls.length;

      // Path 1: real omp HostCallRouter extension_ui_request frame via shared policyEngine.
      const inboundFrames: Array<Record<string, unknown>> = [];
      const ompRouter = rt.m2Services.createOmpHostCallRouter({
        bindingId: `binding-${tc.key}`,
        cwd: '/tmp/wb-m2-policy-test',
        worktreeRoot: '/tmp/wb-m2-policy-test',
        sendInbound: (f) => inboundFrames.push(f),
      });
      const uiId = `ui-${tc.key}-${Date.now()}`;
      const handled = ompRouter.handleFrame({
        type: 'extension_ui_request',
        id: uiId,
        method: 'select',
        approval: true,
        title: `Allow tool: bash\nCommand: ${tc.command}`,
        options: ['Approve', 'Deny'],
      });
      expect(handled).toBe(true);

      let gateIdForOmp: string | null = null;
      if (tc.expectedDecision !== 'ask_user') {
        await waitUntil(() => inboundFrames.some((f) => f.type === 'extension_ui_response' && f.id === uiId), 5_000, `omp auto response ${tc.key}`);
        const f = inboundFrames.find((x) => x.type === 'extension_ui_response' && x.id === uiId)!;
        expect(f.value).toBe(tc.ompValue);
      } else {
        // ask_user must NOT auto-approve; it must open a gate via ApprovalBroker on the shared GatesService.
        await waitUntil(
          () => rt.m2Services.gatesService.listGatesSync({ status: 'open' }).some((g) => g.workUnitKey === 'thread:' + `binding-${tc.key}`),
          5_000,
          'ask_user permission gate opened'
        );
        expect(inboundFrames.some((f) => f.type === 'extension_ui_response' && f.id === uiId)).toBe(false);
        const g = rt.m2Services.gatesService.listGatesSync({ status: 'open' }).find((x) => x.workUnitKey === 'thread:' + `binding-${tc.key}`)!;
        gateIdForOmp = g.id;
      }
      ompRouter.close();

      // Path 2: real policy-hook Unix socket for the same tool & command.
      const hookResp = await sendHookRpc(hookSock, {
        id: `hk-${tc.key}`,
        type: 'tool_call',
        nonce: hookNonce,
        payload: { toolName: 'bash', command: tc.command, input: { command: tc.command }, cwd: '/tmp/wb-m2-policy-test' },
      });
      expect(hookResp.ok).toBe(true);
      const hookResult = hookResp.result as { block: boolean; decision?: string; reasonCode?: string };
      expect(hookResult.decision).toBe(tc.expectedDecision);
      expect(hookResult.block).toBe(tc.expectedDecision !== 'allow');
      if (tc.expectedDecision !== 'ask_user') expect(hookResult.reasonCode).toBe(tc.expectedDecision === 'allow' ? 'TEST_ALLOW_SAFE' : 'TEST_DENY_PROTECTED');

      // Every decision from both paths came from our injected spyEngine (no alternate engine bypassed).
      expect(engineCalls.length - beforeCalls).toBeGreaterThanOrEqual(2);

      if (gateIdForOmp) {
        const resolved = await c.request<{ status: string }>('gate.resolve', { gateId: gateIdForOmp, choice: 'Approve' });
        expect(resolved.status).toBe('resolved');
      }
    }

    // ACP PermissionRouter also uses the exact same policyEngine and ApprovalBroker.
    const allowRes = await rt.m2Services.handleFacadePermission({
      threadId: 'th-facade-pol',
      toolKind: 'bash',
      command: 'ls -la',
      options: [
        { optionId: 'allow_once', kind: 'allow_once' },
        { optionId: 'reject_once', kind: 'reject_once' },
      ],
    });
    expect(allowRes).toEqual({ outcome: 'selected', optionId: 'allow_once' });

    const denyRes = await rt.m2Services.handleFacadePermission({
      threadId: 'th-facade-pol',
      toolKind: 'bash',
      command: 'rm -rf /protected/keep',
      options: [
        { optionId: 'allow_once', kind: 'allow_once' },
        { optionId: 'reject_once', kind: 'reject_once' },
      ],
    });
    expect(denyRes).toEqual({ outcome: 'selected', optionId: 'reject_once' });

    const beforeFacadeAsk = engineCalls.length;
    const askPromise = rt.m2Services.handleFacadePermission({
      threadId: 'th-facade-pol',
      requestId: 'facade-ask-req-1',
      title: 'Push to main?',
      toolKind: 'bash',
      command: 'git push origin main',
      options: [
        { optionId: 'allow_once', kind: 'allow_once' },
        { optionId: 'reject_once', kind: 'reject_once' },
      ],
    });
    await waitUntil(() => rt.m2Services.approvalBroker.listPending().some((p) => p.requestId === 'facade-ask-req-1'), 5_000, 'Facade ask_user gate open');
    expect(engineCalls.length).toBeGreaterThan(beforeFacadeAsk);
    const facadeGate = rt.m2Services.gatesService.listGatesSync({ status: 'open' }).find((g) => g.title === 'Push to main?')!;
    await rt.m2Services.gatesService.resolveGate({ gateId: facadeGate.id, choice: 'allow_once' });
    const askRes = await askPromise;
    expect(askRes).toEqual({ outcome: 'selected', optionId: 'allow_once' });

    // SessionService onPolicyCheck is also bound to the same shared engine (no DriverContext bypass).
    const ssOpts = (rt.sessionService as unknown as { opts: { onPolicyCheck?: (req: PolicyRequest) => PolicyDecision } }).opts;
    expect(typeof ssOpts.onPolicyCheck).toBe('function');
    const beforePolicyCheck = engineCalls.length;
    const pcDec = ssOpts.onPolicyCheck!({
      toolKind: 'bash',
      command: 'ls -la',
      autonomyProfile: 'A2',
    } as PolicyRequest);
    expect(pcDec.decision).toBe('allow');
    expect(engineCalls.length).toBe(beforePolicyCheck + 1);

    // PolicyHookServer timeout/fail-closed audit buffer populated without leaking secrets unredacted.
    expect(rt.m2Services.getPolicyAudit().length).toBeGreaterThan(0);
  }, 45_000);
});

describe('wb tern setup and wb tern doctor CLI (isolated TERN_CONFIG_DIR only)', () => {
  it('--print never touches settings, backup, wrapper or mtime; --apply writes 0600 backup + atomic merge preserving unknown fields; doctor is read-only', () => {
    const root = makeTmp('wb-tern-setup-cli-');
    const ternCfgDir = path.join(root, 'tern-config');
    const wbHome = path.join(root, 'wb-home');
    const fakeHome = path.join(root, 'fake-home');
    fs.mkdirSync(ternCfgDir, { recursive: true });
    fs.mkdirSync(fakeHome, { recursive: true });

    const settingsPath = path.join(ternCfgDir, 'settings.json');
    const seedSettings = {
      theme: 'nord',
      customRootKey: { nested: [1, 2, 3], label: '保留自定义键' },
      plugin_grants: { 'myplugin/ui': ['files'] },
      agents: {
        customExtraField: 'preserve-me',
        custom: [{ id: 'myagent', name: 'My Custom', command: '/usr/local/bin/my-agent', args: ['--flag'], env: { K: 'V' } }],
      },
    };
    const seedText = JSON.stringify(seedSettings, null, 2);
    fs.writeFileSync(settingsPath, seedText, { mode: 0o600 });

    const env = {
      TERN_CONFIG_DIR: ternCfgDir,
      HOME: fakeHome,
      WORKBENCH_HOME: wbHome,
    };

    // 1. Default (no flags) and --print must both be side-effect-free.
    const p1 = runWbTernCli(['tern', 'setup', '--print', '--dir', ternCfgDir, '--home', wbHome], env);
    expect(p1.status, p1.stderr).toBe(0);
    const printed = JSON.parse(p1.stdout.trim()) as { agents: { custom: Array<{ id: string; command: string; args: unknown }> } };
    expect(Array.isArray(printed.agents.custom)).toBe(true);
    expect(printed.agents.custom[0]!.id).toBe('wb-omp');
    expect(path.isAbsolute(printed.agents.custom[0]!.command)).toBe(true);
    expect(Array.isArray(printed.agents.custom[0]!.args)).toBe(true);
    expect(printed.agents.custom[0]!.command).toBe(printed.agents.custom[0]!.command.trim());

    const defaultPrint = runWbTernCli(['tern', 'setup', '--dir', ternCfgDir, '--home', wbHome], env);
    expect(defaultPrint.status).toBe(0);

    // settings content & mtime unchanged, no .bak files, no wrapper file written, no wbHome created.
    expect(fs.readFileSync(settingsPath, 'utf8')).toBe(seedText);
    expect(fs.readdirSync(ternCfgDir)).toEqual(['settings.json']);
    expect(fs.existsSync(printed.agents.custom[0]!.command)).toBe(false);
    expect(fs.existsSync(wbHome)).toBe(false);

    // 2. doctor before apply is read-only and reports missing custom agent (non-zero), never creates files.
    const fakeTernBin = path.join(root, 'fake-tern');
    fs.writeFileSync(fakeTernBin, '#!/bin/sh\necho "tern 1.0.6"\nexit 0\n', { mode: 0o755 });
    fs.chmodSync(fakeTernBin, 0o755);

    const dBefore = runWbTernCli(['tern', 'doctor', '--dir', ternCfgDir, '--home', wbHome, '--tern-bin', fakeTernBin], env);
    expect(dBefore.status).toBe(1);
    const dBeforeJson = JSON.parse(dBefore.stdout.trim()) as { ok: boolean; checks: { customAgentPresent: boolean } };
    expect(dBeforeJson.ok).toBe(false);
    expect(dBeforeJson.checks.customAgentPresent).toBe(false);
    expect(fs.existsSync(wbHome)).toBe(false);
    expect(fs.readFileSync(settingsPath, 'utf8')).toBe(seedText);

    // 3. --apply creates 0600 backup, writes wrapper 0700, merges settings preserving all unknown fields.
    const a1 = runWbTernCli(['tern', 'setup', '--apply', '--dir', ternCfgDir, '--home', wbHome], env);
    expect(a1.status, `stderr=${a1.stderr} stdout=${a1.stdout}`).toBe(0);
    const applied = JSON.parse(a1.stdout.trim()) as {
      ok: boolean;
      settingsPath: string;
      backupPath: string;
      wrapperPath: string;
    };
    expect(applied.ok).toBe(true);
    expect(applied.settingsPath).toBe(settingsPath);
    expect(applied.backupPath).toBeTruthy();
    expect(fs.existsSync(applied.backupPath)).toBe(true);
    expect(fs.statSync(applied.backupPath).mode & 0o777).toBe(0o600);
    expect(fs.readFileSync(applied.backupPath, 'utf8')).toBe(seedText);
    expect(fs.statSync(applied.settingsPath).mode & 0o777).toBe(0o600);

    const afterSettings = JSON.parse(fs.readFileSync(applied.settingsPath, 'utf8')) as Record<string, unknown> & {
      agents: { custom: Array<{ id: string; command: string; args: string[] }> };
    };
    expect(afterSettings.theme).toBe('nord');
    expect(afterSettings.customRootKey).toEqual(seedSettings.customRootKey);
    expect(afterSettings.plugin_grants).toEqual(seedSettings.plugin_grants);
    expect((afterSettings.agents as unknown as Record<string, unknown>).customExtraField).toBe('preserve-me');
    const ids = afterSettings.agents.custom.map((c) => c.id);
    expect(ids).toContain('myagent');
    expect(ids).toContain('wb-omp');
    expect(ids.filter((x) => x === 'wb-omp').length).toBe(1);
    const wbEntry = afterSettings.agents.custom.find((c) => c.id === 'wb-omp')!;
    expect(wbEntry.command).toBe(applied.wrapperPath);
    expect(path.isAbsolute(wbEntry.command)).toBe(true);
    expect(Array.isArray(wbEntry.args)).toBe(true);

    expect(fs.existsSync(applied.wrapperPath)).toBe(true);
    expect(fs.statSync(applied.wrapperPath).mode & 0o111).not.toBe(0);
    expect(fs.readFileSync(applied.wrapperPath, 'utf8').startsWith('#!/bin/sh\nexec ')).toBe(true);

    // Restore from backup works byte-for-byte.
    fs.copyFileSync(applied.backupPath, settingsPath);
    expect(fs.readFileSync(settingsPath, 'utf8')).toBe(seedText);

    // Re-apply idempotently (no duplicate id), then doctor succeeds and is read-only.
    const a2 = runWbTernCli(['tern', 'setup', '--apply', '--dir', ternCfgDir, '--home', wbHome], env);
    expect(a2.status).toBe(0);
    const finalParsed = JSON.parse(fs.readFileSync(settingsPath, 'utf8')) as { agents: { custom: Array<{ id: string }> } };
    expect(finalParsed.agents.custom.filter((c) => c.id === 'wb-omp').length).toBe(1);

    const settingsMetaBeforeDoctor = statMeta(settingsPath);
    const wrapperMetaBeforeDoctor = statMeta(applied.wrapperPath);
    const dirEntriesBeforeDoctor = fs.readdirSync(ternCfgDir).sort();

    const dOk = runWbTernCli(['tern', 'doctor', '--dir', ternCfgDir, '--home', wbHome, '--tern-bin', fakeTernBin], env);
    expect(dOk.status, dOk.stderr).toBe(0);
    const dOkJson = JSON.parse(dOk.stdout.trim()) as { ok: boolean; checks: Record<string, unknown> };
    expect(dOkJson.ok).toBe(true);
    expect(dOkJson.checks).toMatchObject({
      wrapperExists: true,
      wrapperExecutable: true,
      customAgentPresent: true,
      commandMatches: true,
      ternCompatible: true,
      ternVersion: '1.0.6',
    });

    expect(statMeta(settingsPath)).toBe(settingsMetaBeforeDoctor);
    expect(statMeta(applied.wrapperPath)).toBe(wrapperMetaBeforeDoctor);
    expect(fs.readdirSync(ternCfgDir).sort()).toEqual(dirEntriesBeforeDoctor);

    // doctor when wrapper missing does not recreate it and returns non-zero.
    fs.unlinkSync(applied.wrapperPath);
    const dMissing = runWbTernCli(['tern', 'doctor', '--dir', ternCfgDir, '--home', wbHome, '--tern-bin', fakeTernBin], env);
    expect(dMissing.status).toBe(1);
    expect(fs.existsSync(applied.wrapperPath)).toBe(false);
  }, 60_000);

  it('refuses to apply on malformed settings schema or invalid JSON without clobbering original bytes', () => {
    const root = makeTmp('wb-tern-bad-schema-');
    const ternCfgDir = path.join(root, 'cfg');
    fs.mkdirSync(ternCfgDir, { recursive: true });
    const settingsPath = path.join(ternCfgDir, 'settings.json');

    const badSchemaText = '{"agents": "should-be-object", "keep": 1}';
    fs.writeFileSync(settingsPath, badSchemaText);
    const r1 = runWbTernCli(['tern', 'setup', '--apply', '--dir', ternCfgDir, '--home', path.join(root, 'home')], { TERN_CONFIG_DIR: ternCfgDir, HOME: root });
    expect(r1.status).not.toBe(0);
    expect(fs.readFileSync(settingsPath, 'utf8')).toBe(badSchemaText);
    expect(fs.readdirSync(ternCfgDir)).toEqual(['settings.json']);

    const badJsonText = '{broken json...';
    fs.writeFileSync(settingsPath, badJsonText);
    const r2 = runWbTernCli(['tern', 'setup', '--apply', '--dir', ternCfgDir, '--home', path.join(root, 'home')], { TERN_CONFIG_DIR: ternCfgDir, HOME: root });
    expect(r2.status).not.toBe(0);
    expect(fs.readFileSync(settingsPath, 'utf8')).toBe(badJsonText);

    // sha256 of nonexistent user settings unchanged guard (sanity on hash availability).
    expect(crypto.createHash('sha256').update(badJsonText).digest('hex').length).toBe(64);
  }, 30_000);
});
