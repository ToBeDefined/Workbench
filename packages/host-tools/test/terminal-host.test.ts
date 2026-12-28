import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import type { PolicyDecision, PolicyRequest } from '@wb/contracts/policy';
import { TerminalHost, isGroupAlive, type TerminalHostContext } from '../src/terminals.js';
import { TerminalByteRingBuffer } from '../src/terminal-store.js';
import { buildTerminalEnv, redactEnvEntriesForAudit } from '../src/env-sanitize.js';

let base = '';
let rootA = '';
let rootB = '';
let outside = '';
let host: TerminalHost;
const sessionIds = new Set<string>();

beforeEach(() => {
  base = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-term-test-'));
  const realBase = fs.realpathSync.native(base);
  rootA = path.join(realBase, 'rootA');
  rootB = path.join(realBase, 'rootB');
  outside = path.join(realBase, 'outside');
  fs.mkdirSync(rootA, { recursive: true });
  fs.mkdirSync(rootB, { recursive: true });
  fs.mkdirSync(outside, { recursive: true });
  host = new TerminalHost({ defaultOutputByteLimit: 16 * 1024 });
});

afterEach(async () => {
  for (const sid of sessionIds) {
    await host.closeSession(sid);
  }
  sessionIds.clear();
  fs.rmSync(base, { recursive: true, force: true });
});

function makeCtx(overrides: Partial<TerminalHostContext> = {}): TerminalHostContext {
  const sid = 'sess_term_' + Math.random().toString(36).slice(2, 8);
  sessionIds.add(sid);
  return {
    rootSet: [rootA, rootB],
    sessionId: sid,
    cwd: rootA,
    ...overrides,
  };
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

async function waitUntil(cond: () => boolean, timeoutMs = 2_500): Promise<boolean> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (cond()) return true;
    await sleep(15);
  }
  return cond();
}

function resultOf<T>(r: { result?: T; error?: { message: string } }): T {
  if (r.error) throw new Error(`expected result, got error: ${r.error.message}`);
  return r.result as T;
}

describe('terminal/create cwd containment and session defaults', () => {
  it('rejects cwd escaping rootSet (`..`, absolute outside, symlink dir) and defaults cwd to session cwd', async () => {
    const ctx = makeCtx({ cwd: rootB });
    for (const badCwd of [`${rootA}/../outside`, outside, `${rootA}/../../${path.basename(rootB)}`]) {
      const r = await host.handle('terminal/create', { sessionId: ctx.sessionId, command: '/bin/echo', args: ['hi'], cwd: badCwd }, ctx);
      expect(r.error).toBeDefined();
      expect(r.error?.data?.domainCode).toBe('POLICY_DENIED');
    }

    const linkOut = path.join(rootA, 'link-out');
    fs.symlinkSync(outside, linkOut, 'dir');
    const linkR = await host.handle('terminal/create', { sessionId: ctx.sessionId, command: '/bin/echo', args: ['hi'], cwd: linkOut }, ctx);
    expect(linkR.error).toBeDefined();

    // Default cwd uses ctx.cwd (rootB, not first root rootA)
    const c = await host.handle('terminal/create', { sessionId: ctx.sessionId, command: '/bin/pwd', args: [] }, ctx);
    const { terminalId } = resultOf<{ terminalId: string }>(c);
    await host.handle('terminal/wait_for_exit', { sessionId: ctx.sessionId, terminalId }, ctx);
    const out = resultOf<{ output: string }>(await host.handle('terminal/output', { sessionId: ctx.sessionId, terminalId }, ctx));
    expect(out.output.trim()).toBe(fs.realpathSync.native(rootB));
    await host.handle('terminal/release', { sessionId: ctx.sessionId, terminalId }, ctx);

    // Structured rootSet cwd used when ctx.cwd omitted
    const ctx2: TerminalHostContext = { rootSet: { roots: [rootA], write: [rootA], cwd: rootA }, sessionId: 'sess_struct' };
    sessionIds.add(ctx2.sessionId);
    const c2 = await host.handle('terminal/create', { sessionId: ctx2.sessionId, command: '/bin/pwd' }, ctx2);
    const t2 = resultOf<{ terminalId: string }>(c2).terminalId;
    await host.handle('terminal/wait_for_exit', { sessionId: ctx2.sessionId, terminalId: t2 }, ctx2);
    const out2 = resultOf<{ output: string }>(await host.handle('terminal/output', { sessionId: ctx2.sessionId, terminalId: t2 }, ctx2));
    expect(out2.output.trim()).toBe(rootA);
    await host.handle('terminal/release', { sessionId: ctx2.sessionId, terminalId: t2 }, ctx2);

    // sessionId mismatch rejected
    const mismatch = await host.handle('terminal/create', { sessionId: 'other-session', command: '/bin/echo', args: ['x'], cwd: rootA }, ctx);
    expect(mismatch.error).toBeDefined();
    expect(mismatch.error?.data?.reasonCode).toBe('session_id_mismatch');
  });

  it('enforces shell policy deny and policy exceptions fail closed without spawning', async () => {
    let policyCalls = 0;
    const denyPolicy = {
      evaluate: (_req: PolicyRequest): PolicyDecision => {
        policyCalls += 1;
        return { decision: 'deny', reasonCode: 'custom_shell_deny', ruleId: 'r', matchedSummary: 'denied by test policy' };
      },
    };
    const ctx = makeCtx({ policy: denyPolicy });
    const r = await host.handle('terminal/create', { sessionId: ctx.sessionId, command: '/bin/echo', args: ['forbidden'] }, ctx);
    expect(r.error).toBeDefined();
    expect(r.error?.data?.reasonCode).toBe('custom_shell_deny');
    expect(policyCalls).toBe(1);
    expect(host.store.size).toBe(0);

    const throwingPolicy = { evaluate: () => { throw new Error('db offline'); } };
    const r2 = await host.handle('terminal/create', { sessionId: ctx.sessionId, command: '/bin/echo' }, makeCtx({ sessionId: ctx.sessionId, policy: throwingPolicy }));
    expect(r2.error).toBeDefined();
    expect(r2.error?.data?.reasonCode).toBe('terminal_policy_error');
  });
});

describe('terminal environment sanitization and audit redaction', () => {
  it('forces PAGER/GIT_PAGER/non-interactive env and redacts secrets in audit callbacks', async () => {
    const audits: Array<Record<string, unknown>> = [];
    const h = new TerminalHost({ onAudit: (e) => audits.push(e) });
    const ctx = makeCtx();
    const code = 'console.log(JSON.stringify({pager: process.env.PAGER, gp: process.env.GIT_PAGER, mine: process.env.MY_VAR, ci: process.env.CI, gt: process.env.GIT_TERMINAL_PROMPT}))';
    const r = await h.handle('terminal/create', {
      sessionId: ctx.sessionId,
      command: process.execPath,
      args: ['-e', code],
      env: [
        { name: 'MY_VAR', value: 'hello-123' },
        { name: 'MY_API_TOKEN', value: 'top-secret-token-value-999' },
      ],
    }, ctx);
    const { terminalId } = resultOf<{ terminalId: string }>(r);
    const w = resultOf<{ exitCode?: number | null }>(await h.handle('terminal/wait_for_exit', { sessionId: ctx.sessionId, terminalId }, ctx));
    expect(w.exitCode).toBe(0);
    const out = resultOf<{ output: string }>(await h.handle('terminal/output', { sessionId: ctx.sessionId, terminalId }, ctx));
    const parsed = JSON.parse(out.output.trim());
    expect(parsed).toEqual({ pager: '', gp: 'cat', mine: 'hello-123', ci: '1', gt: '0' });

    expect(audits.length).toBe(1);
    const auditJson = JSON.stringify(audits[0]);
    expect(auditJson).not.toContain('top-secret-token-value-999');
    expect(auditJson).toContain('<redacted>');

    await h.handle('terminal/release', { sessionId: ctx.sessionId, terminalId }, ctx);
  });

  it('rejects dangerous env overrides (LD_PRELOAD, PAGER, BASH_ENV) and invalid env names', async () => {
    for (const env of [
      [{ name: 'LD_PRELOAD', value: '/tmp/evil.dylib' }],
      [{ name: 'PAGER', value: 'less' }],
      [{ name: 'BASH_ENV', value: '/tmp/evil.sh' }],
      [{ name: '1BAD_NAME', value: 'x' }],
      [{ name: 'OK_NAME', value: 123 }],
    ]) {
      const built = buildTerminalEnv(env);
      expect(built.ok).toBe(false);
    }
    const redacted = redactEnvEntriesForAudit([{ name: 'API_TOKEN', value: 'abc' }, { name: 'SAFE', value: 'ok' }]) as Array<{ value: string }>;
    expect(redacted[0]!.value).toBe('<redacted>');
    expect(redacted[1]!.value).toBe('ok');
  });
});

describe('terminal output byte limit truncation and UTF-8 boundary safety', () => {
  it('truncates long output to outputByteLimit with truncated=true and exitStatus on completion', async () => {
    const ctx = makeCtx();
    const r = await host.handle('terminal/create', {
      sessionId: ctx.sessionId,
      command: process.execPath,
      args: ['-e', 'process.stdout.write("0123456789".repeat(300))'],
      outputByteLimit: 128,
    }, ctx);
    const { terminalId } = resultOf<{ terminalId: string }>(r);
    const w = resultOf<{ exitCode?: number | null; signal?: string | null }>(await host.handle('terminal/wait_for_exit', { sessionId: ctx.sessionId, terminalId }, ctx));
    expect(w.exitCode).toBe(0);

    const out = resultOf<{ output: string; truncated: boolean; exitStatus?: { exitCode?: number | null } }>(await host.handle('terminal/output', { sessionId: ctx.sessionId, terminalId }, ctx));
    expect(out.truncated).toBe(true);
    expect(Buffer.byteLength(out.output, 'utf8')).toBeLessThanOrEqual(128);
    expect(out.output.length).toBeGreaterThan(50);
    expect(out.exitStatus?.exitCode).toBe(0);

    // Short output not truncated
    const r2 = await host.handle('terminal/create', { sessionId: ctx.sessionId, command: '/usr/bin/printf', args: ['short-out'], outputByteLimit: 1024 }, ctx);
    const t2 = resultOf<{ terminalId: string }>(r2).terminalId;
    await host.handle('terminal/wait_for_exit', { sessionId: ctx.sessionId, terminalId: t2 }, ctx);
    const out2 = resultOf<{ output: string; truncated: boolean }>(await host.handle('terminal/output', { sessionId: ctx.sessionId, terminalId: t2 }, ctx));
    expect(out2.output).toBe('short-out');
    expect(out2.truncated).toBe(false);

    await host.handle('terminal/release', { sessionId: ctx.sessionId, terminalId }, ctx);
    await host.handle('terminal/release', { sessionId: ctx.sessionId, terminalId: t2 }, ctx);
  });

  it('never cuts multi-byte UTF-8 characters when truncating at byte limit', async () => {
    const ctx = makeCtx();
    const r = await host.handle('terminal/create', {
      sessionId: ctx.sessionId,
      command: process.execPath,
      args: ['-e', 'process.stdout.write("中文测试🚀".repeat(200))'],
      outputByteLimit: 101,
    }, ctx);
    const { terminalId } = resultOf<{ terminalId: string }>(r);
    await host.handle('terminal/wait_for_exit', { sessionId: ctx.sessionId, terminalId }, ctx);
    const out = resultOf<{ output: string; truncated: boolean }>(await host.handle('terminal/output', { sessionId: ctx.sessionId, terminalId }, ctx));
    expect(out.truncated).toBe(true);
    expect(Buffer.byteLength(out.output, 'utf8')).toBeLessThanOrEqual(101);
    expect(out.output).not.toContain('�');
    expect(out.output.length).toBeGreaterThan(5);

    const ring = new TerminalByteRingBuffer(10);
    ring.append(Buffer.from('汉汉字汉', 'utf8')); // 4 * 3 = 12 bytes
    const s = ring.snapshot();
    expect(s.truncated).toBe(true);
    expect(s.output).not.toContain('�');
    await host.handle('terminal/release', { sessionId: ctx.sessionId, terminalId }, ctx);
  });
});

describe('terminal kill vs release, session cancel and cross-session ownership', () => {
  it('kill terminates whole process group without releasing; release frees and subsequent output errors', async () => {
    const ctx = makeCtx();
    const r = await host.handle('terminal/create', {
      sessionId: ctx.sessionId,
      command: '/bin/sh',
      args: ['-c', 'sleep 30 & echo started_bg; sleep 30'],
    }, ctx);
    const { terminalId } = resultOf<{ terminalId: string }>(r);
    const rec = host.store.get(terminalId)!;
    expect(await waitUntil(() => rec.ring.snapshot().output.includes('started_bg'))).toBe(true);
    expect(isGroupAlive(rec.pgid)).toBe(true);

    // kill: does NOT release
    const k = await host.handle('terminal/kill', { sessionId: ctx.sessionId, terminalId }, ctx);
    expect(k.error).toBeUndefined();
    expect(k.result).toEqual({});
    expect(await waitUntil(() => !isGroupAlive(rec.pgid), 2_000)).toBe(true);

    // still readable after kill (terminal not released)
    const outAfterKill = await host.handle('terminal/output', { sessionId: ctx.sessionId, terminalId }, ctx);
    expect(outAfterKill.error).toBeUndefined();
    await host.handle('terminal/wait_for_exit', { sessionId: ctx.sessionId, terminalId }, ctx);

    // release then output returns error
    const rel = await host.handle('terminal/release', { sessionId: ctx.sessionId, terminalId }, ctx);
    expect(rel.error).toBeUndefined();
    const outAfterRelease = await host.handle('terminal/output', { sessionId: ctx.sessionId, terminalId }, ctx);
    expect(outAfterRelease.result).toBeUndefined();
    expect(outAfterRelease.error?.data?.reasonCode).toBe('terminal_released');
  });

  it('session cancel kills running sleep process group and settles pending wait_for_exit; release cleans up', async () => {
    const ctx = makeCtx();
    const r = await host.handle('terminal/create', {
      sessionId: ctx.sessionId,
      command: '/bin/sh',
      args: ['-c', 'sleep 30'],
    }, ctx);
    const { terminalId } = resultOf<{ terminalId: string }>(r);
    const rec = host.store.get(terminalId)!;

    const waitPromise = host.handle('terminal/wait_for_exit', { sessionId: ctx.sessionId, terminalId }, ctx);
    await sleep(50);
    host.cancelSession(ctx.sessionId);

    const w = await Promise.race([
      waitPromise,
      sleep(2_000).then(() => ({ timeoutMarker: true }) as unknown as Awaited<typeof waitPromise>),
    ]);
    expect('timeoutMarker' in w).toBe(false); // wait_for_exit must settle promptly on session cancel
    expect(await waitUntil(() => !isGroupAlive(rec.pgid), 2_000)).toBe(true);

    const rel = await host.handle('terminal/release', { sessionId: ctx.sessionId, terminalId }, ctx);
    expect(rel.error).toBeUndefined();
    const out = await host.handle('terminal/output', { sessionId: ctx.sessionId, terminalId }, ctx);
    expect(out.error).toBeDefined();
  });

  it('wait_for_exit timeout timer fires structured error and cross-session access is denied (BOLA guard)', async () => {
    const h = new TerminalHost({ defaultWaitTimeoutMs: 150 });
    const ctxA: TerminalHostContext = { rootSet: [rootA], sessionId: 'sess_A', cwd: rootA };
    const ctxB: TerminalHostContext = { rootSet: [rootA], sessionId: 'sess_B', cwd: rootA };
    sessionIds.add(ctxA.sessionId);
    sessionIds.add(ctxB.sessionId);

    const r = await h.handle('terminal/create', { sessionId: 'sess_A', command: '/bin/sleep', args: ['30'] }, ctxA);
    const { terminalId } = resultOf<{ terminalId: string }>(r);

    const outB = await h.handle('terminal/output', { sessionId: 'sess_B', terminalId }, ctxB);
    expect(outB.error?.data?.reasonCode).toBe('terminal_cross_session_forbidden');
    const relB = await h.handle('terminal/release', { sessionId: 'sess_B', terminalId }, ctxB);
    expect(relB.error?.data?.reasonCode).toBe('terminal_cross_session_forbidden');

    const w = await h.handle('terminal/wait_for_exit', { sessionId: 'sess_A', terminalId }, ctxA);
    expect(w.error?.data?.reasonCode).toBe('wait_for_exit_timeout');

    await h.closeSession('sess_A');
    expect(h.store.countUnreleased('sess_A')).toBe(0);
  });

  it('session close reclaims all unreleased background terminals without leaving orphan processes', async () => {
    const sid = 'sess_orphan_sweep';
    sessionIds.add(sid);
    const ctx: TerminalHostContext = { rootSet: [rootA], sessionId: sid, cwd: rootA };
    const pgids: number[] = [];
    for (let i = 0; i < 3; i++) {
      const r = await host.handle('terminal/create', { sessionId: sid, command: '/bin/sh', args: ['-c', 'sleep 30'] }, ctx);
      const tid = resultOf<{ terminalId: string }>(r).terminalId;
      pgids.push(host.store.get(tid)!.pgid);
    }
    expect(host.store.countUnreleased(sid)).toBe(3);

    const clean1 = await host.closeSession(sid);
    expect(clean1.killedAndReleased).toBe(3);
    expect(host.store.countUnreleased(sid)).toBe(0);
    expect(await waitUntil(() => pgids.every((pg) => !isGroupAlive(pg)), 2_500)).toBe(true);

    // Idempotent second close releases 0 more
    const clean2 = await host.closeSession(sid);
    expect(clean2.killedAndReleased).toBe(0);
  });
});
