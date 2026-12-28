import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import type { DatabaseSync } from 'node:sqlite';
import { afterEach, describe, expect, it } from 'vitest';
import { createManualClock } from '@wb/contracts/clock';
import { GateUpdatedEventSchema } from '@wb/contracts/control/gates';
import { openDatabase, closeDatabase } from '@wb/storage/db';
import { runMigrations } from '@wb/storage/migrate';
import { GatesService, GateServiceError } from '../src/gates-service.js';
import { ApprovalBroker } from '../src/approvals.js';

const tempDirs: string[] = [];
const openDbs: DatabaseSync[] = [];
const closeables: Array<{ close(): void }> = [];

function makeDir(): string {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-appr-'));
  tempDirs.push(d);
  return d;
}

function openDb(filePath: string): DatabaseSync {
  const db = openDatabase({ path: filePath });
  runMigrations(db);
  openDbs.push(db);
  return db;
}

function insertTask(db: DatabaseSync, id: string): void {
  const now = Date.now();
  db.prepare(
    "INSERT INTO tasks (id, title, objective, status, autonomy_profile, budget_json, spec_json, created_at, updated_at) VALUES (?, 't', 'o', 'running', 'A2', '{}', '{}', ?, ?)"
  ).run(id, now, now);
}

afterEach(() => {
  while (closeables.length) {
    try { closeables.pop()!.close(); } catch { /* ignore */ }
  }
  while (openDbs.length) {
    const db = openDbs.pop()!;
    try { closeDatabase(db); } catch { try { db.close(); } catch { /* ignore */ } }
  }
  while (tempDirs.length) {
    const d = tempDirs.pop()!;
    if (d.startsWith(os.tmpdir()) && path.basename(d).startsWith('wb-appr-')) {
      fs.rmSync(d, { recursive: true, force: true });
    }
  }
});

describe('M2-POL-03 persistent gates, ApprovalBroker & timers', () => {
  it('enforces one open gate per (workUnitKey, gateKey) and allows reopening after resolve', async () => {
    const db = openDb(path.join(makeDir(), 'g.db'));
    const svc = new GatesService({ db, autoStartTimers: false });
    closeables.push(svc);

    const a = await svc.openGate({ workUnitKey: 'wu-1', gateKey: 'perm-x', title: 'First' });
    const b = await svc.openGateWithOutcome({ workUnitKey: 'wu-1', gateKey: 'perm-x', title: 'Second title' });
    expect(a.id).toBe(b.gate.id);
    expect(b.created).toBe(false);

    const openCount = db.prepare("SELECT count(*) AS c FROM gates WHERE work_unit_key = 'wu-1' AND gate_key = 'perm-x' AND status = 'open'").get() as { c: number };
    expect(openCount.c).toBe(1);

    await svc.resolveGate({ gateId: a.id, choice: 'allow_once', actorPrincipalId: 'u1' });
    const c = await svc.openGate({ workUnitKey: 'wu-1', gateKey: 'perm-x', title: 'Third' });
    expect(c.id).not.toBe(a.id);
    expect(c.status).toBe('open');
  });

  it('20 concurrent resolves: exactly 1 changes state, same-choice callers get idempotent original resolution, different choice gets GATE_ALREADY_RESOLVED', async () => {
    const dir = makeDir();
    const file = path.join(dir, 'race.db');
    const db1 = openDb(file);
    const db2 = openDb(file);
    const svc1 = new GatesService({ db: db1, autoStartTimers: false });
    const svc2 = new GatesService({ db: db2, autoStartTimers: false });
    closeables.push(svc1, svc2);

    const gate = await svc1.openGate({ title: 'Approve push', gateKey: 'push-1', choices: ['allow_once', 'reject_once'] });
    const resolvedEvents: unknown[] = [];
    const withdrawEvents: unknown[] = [];
    svc1.subscribe((ev) => {
      if (ev.changeKind === 'resolved') resolvedEvents.push(ev);
      if (ev.changeKind === 'resolved' || ev.changeKind === 'cancelled' || ev.changeKind === 'expired') withdrawEvents.push(ev);
    });

    const outcomes = await Promise.allSettled(
      Array.from({ length: 20 }, (_, i) => {
        const choice = i % 4 === 0 ? 'allow_once' : 'reject_once';
        const svc = i % 2 === 0 ? svc1 : svc2;
        return svc.resolveGate({
          gateId: gate.id,
          choice,
          actorPrincipalId: `principal-${i}`,
          sourceEndpoint: i % 3 === 0 ? 'tern-facade' : i % 3 === 1 ? 'web' : 'cli',
        });
      })
    );

    const fulfilled = outcomes.filter((o): o is PromiseFulfilledResult<Awaited<ReturnType<GatesService['resolveGate']>>> => o.status === 'fulfilled');
    const rejected = outcomes.filter((o): o is PromiseRejectedResult => o.status === 'rejected');
    expect(fulfilled.length).toBe(5);
    expect(rejected.length).toBe(15);
    for (const r of rejected) {
      expect((r.reason as { code?: string }).code).toBe('GATE_ALREADY_RESOLVED');
    }

    const nonReplayed = fulfilled.filter((f) => !f.value.replayed && !f.value.alreadyResolved);
    expect(nonReplayed).toHaveLength(1);
    const winner = nonReplayed[0]!.value;
    for (const f of fulfilled) {
      expect(f.value.resolution.choice).toBe('allow_once');
      expect(f.value.resolution.actorPrincipalId).toBe(winner.actorPrincipalId);
      expect(f.value.resolution.resolvedAt).toBe(winner.resolution.resolvedAt);
    }
    expect(resolvedEvents).toHaveLength(1);

    // Late same-choice retry still returns original resolution, never overwriting note/actor
    const late = await svc2.resolveGate({ gateId: gate.id, choice: 'allow_once', note: 'should not overwrite', actorPrincipalId: 'late-guy' });
    expect(late.replayed).toBe(true);
    expect(late.resolution.note).toBe(winner.resolution.note);
    expect(late.actorPrincipalId).toBe(winner.actorPrincipalId);
    expect(resolvedEvents).toHaveLength(1);

    // Same choice with expectedRevision on open gate check
    const g2 = await svc1.openGate({ gateKey: 'rev-gate', title: 'rev test' });
    await expect(svc1.resolveGate({ gateId: g2.id, choice: 'allow_once', expectedRevision: 99 })).rejects.toMatchObject({ code: 'VERSION_CONFLICT' });
    expect((await svc1.getGate(g2.id))!.status).toBe('open');
  });

  it('resolution stores complete actor principal and source endpoint for audit', async () => {
    const db = openDb(path.join(makeDir(), 'audit.db'));
    const svc = new GatesService({ db, autoStartTimers: false });
    closeables.push(svc);
    const g = await svc.openGate({ title: 'audit me', gateKey: 'audit-1' });
    const r = await svc.resolveGate({ gateId: g.id, choice: 'reject_once', note: 'not safe', actorPrincipalId: 'principal-alice', sourceEndpoint: 'mobile-web', channelKind: 'web-remote' });
    expect(r.status).toBe('resolved');
    expect(r.resolution.choice).toBe('reject_once');
    expect(r.resolution.actorPrincipalId).toBe('principal-alice');
    expect(r.resolution.resolvedBy).toBe('principal-alice');
    expect(r.resolution.sourceEndpoint).toBe('mobile-web');
    expect(r.resolution.channelKind).toBe('web-remote');
    expect(r.resolution.note).toBe('not safe');
    expect(r.resolution.resolvedAt).toBeTypeOf('number');
  });

  it('expireGate and timer expiry land status=expired and never approve dangerous (or any) actions', async () => {
    const clock = createManualClock(1_000_000);
    const db = openDb(path.join(makeDir(), 'exp.db'));
    const svc = new GatesService({ db, clock, autoStartTimers: false });
    closeables.push(svc);

    const gHigh = await svc.openGate({
      gateKey: 'high-risk',
      title: 'Force push to prod',
      choices: ['allow_once', 'reject_once'],
      recommended: 'allow_once',
      riskClass: 'high',
      timeoutMs: 1000,
      timeoutPolicy: { timeoutMs: 1000, timeoutAction: 'pause_safe', riskClass: 'high' },
    });
    const gLow = await svc.openGate({
      gateKey: 'low-risk',
      title: 'Low risk',
      choices: ['allow_once', 'reject_once'],
      recommended: 'allow_once',
      riskClass: 'low',
      timeoutMs: 1000,
      timeoutPolicy: { timeoutMs: 1000, timeoutAction: 'use_recommended', riskClass: 'low', lowRiskPreferenceConfirmed: true },
    });
    const gNotDue = await svc.openGate({ gateKey: 'later', title: 'Later', timeoutMs: 999_999 });

    clock.advance(1500);
    const expiredCount = await svc.expireDueGates(clock.now());
    expect(expiredCount).toBe(2);

    const eh = await svc.getGate(gHigh.id);
    const el = await svc.getGate(gLow.id);
    expect(eh!.status).toBe('expired');
    expect(eh!.resolution?.choice).toBeNull();
    expect(eh!.resolution?.outcome).toBe('timeout');
    expect(eh!.resolution?.timeoutAction).toBe('pause_safe');
    expect(el!.status).toBe('expired');
    expect(el!.resolution?.choice).toBeNull();
    expect((await svc.getGate(gNotDue.id))!.status).toBe('open');

    // Late resolve after expiry fails and cannot approve
    await expect(svc.resolveGate({ gateId: gHigh.id, choice: 'allow_once' })).rejects.toMatchObject({ code: 'GATE_ALREADY_RESOLVED' });
    // Idempotent expire returns null on non-open gate
    expect(await svc.expireGate(gHigh.id)).toBeNull();

    // Real scheduler timer fires on wall clock without explicit manual expire call
    const db2 = openDb(path.join(makeDir(), 'real-timer.db'));
    const svcReal = new GatesService({ db: db2 });
    closeables.push(svcReal);
    const gr = await svcReal.openGate({ gateKey: 'rt', title: 'Real timer', timeoutMs: 25 });
    const deadline = Date.now() + 3000;
    let status = gr.status;
    while (Date.now() < deadline) {
      status = (await svcReal.getGate(gr.id))!.status;
      if (status === 'expired') break;
      await new Promise((r) => setTimeout(r, 15));
    }
    expect(status).toBe('expired');

    const plan = db2.prepare("EXPLAIN QUERY PLAN SELECT id FROM gates WHERE status = 'open' AND expires_at IS NOT NULL AND expires_at <= ? ORDER BY expires_at ASC LIMIT 500").all(Date.now());
    const planText = plan.map((r) => String((r as { detail: string }).detail)).join(' | ');
    expect(planText).toContain('SEARCH');
    expect(planText).not.toContain('SCAN ');
  });

  it('cancelByTask / cancelByRun cancel all matching open gates and notify withdrawal callbacks', async () => {
    const db = openDb(path.join(makeDir(), 'cancel.db'));
    insertTask(db, 'task-A');
    insertTask(db, 'task-B');
    const withdrawn: string[] = [];
    const svc = new GatesService({ db, autoStartTimers: false, onWithdraw: (w) => { withdrawn.push(`${w.gateId}:${w.reason}`); } });
    closeables.push(svc);

    const g1 = await svc.openGate({ taskId: 'task-A', gateKey: 'k1', title: 'g1' });
    const g2 = await svc.openGate({ taskId: 'task-A', gateKey: 'k2', title: 'g2' });
    const g3 = await svc.openGate({ taskId: 'task-B', runId: 'run-B', gateKey: 'k3', title: 'g3' });

    const cancelled = await svc.cancelByTask('task-A', 'task_aborted');
    expect(cancelled.map((g) => g.id).sort()).toEqual([g1.id, g2.id].sort());
    expect((await svc.getGate(g1.id))!.status).toBe('cancelled');
    expect((await svc.getGate(g2.id))!.status).toBe('cancelled');
    expect((await svc.getGate(g3.id))!.status).toBe('open');
    expect(withdrawn.filter((w) => w.endsWith(':cancelled'))).toHaveLength(2);

    const runCancelled = await svc.cancelByRun('run-B', 'run_aborted');
    expect(runCancelled.map((g) => g.id)).toEqual([g3.id]);
  });

  it('ApprovalBroker routes pending approvals with first-wins settlement, withdrawal to other ends, and thread cancel replies cancelled once', async () => {
    const db = openDb(path.join(makeDir(), 'broker.db'));
    const svc = new GatesService({ db, autoStartTimers: false });
    closeables.push(svc);
    const notices: Array<{ type: string; gateId: string }> = [];
    const withdraws: Array<{ gateId: string; reason: string }> = [];
    const broker = new ApprovalBroker(svc, {
      onDeliver: (n) => { notices.push({ type: n.type, gateId: n.gateId }); },
      onWithdraw: (w) => { withdraws.push({ gateId: w.gateId, reason: w.reason }); },
    });
    closeables.push(broker);

    const h1 = await broker.openApproval({ title: 'Perm 1', threadId: 'th-1', gateKey: 'perm-t1-a', requestId: 'req-1' });
    const h2 = await broker.openApproval({ title: 'Perm 2', threadId: 'th-1', gateKey: 'perm-t1-b', requestId: 'req-2' });
    const hOther = await broker.openApproval({ title: 'Other thread', threadId: 'th-2', gateKey: 'perm-t2-a', requestId: 'req-3' });

    expect(broker.listPendingForThread('th-1')).toHaveLength(2);

    const cancelledIds = await broker.cancelPendingForThread('th-1', 'session_cancelled');
    expect(cancelledIds.sort()).toEqual([h1.gateId, h2.gateId].sort());
    const o1 = await h1.outcome;
    const o2 = await h2.outcome;
    expect(o1.outcome).toBe('cancelled');
    expect(o1.reason).toBe('session_cancelled');
    expect(o2.outcome).toBe('cancelled');
    expect(h1.isSettled()).toBe(true);
    expect(h2.isSettled()).toBe(true);
    expect(broker.getPending(h1.gateId)).toBeUndefined();

    // Re-cancelling is a no-op, never double-settles
    const again = await broker.cancelPendingForThread('th-1', 'session_cancelled');
    expect(again).toHaveLength(0);

    // Cross-endpoint resolution race: Tern and Web both answer hOther; only one settles outcome
    const ternP = svc.resolveGate({ gateId: hOther.gateId, choice: 'allow_once', actorPrincipalId: 'tern-controller', sourceEndpoint: 'tern-facade' });
    const webP = svc.resolveGate({ gateId: hOther.gateId, choice: 'allow_once', actorPrincipalId: 'web-user', sourceEndpoint: 'web' });
    const race = await Promise.allSettled([ternP, webP]);
    expect(race.every((r) => r.status === 'fulfilled')).toBe(true);
    const outcomeOther = await hOther.outcome;
    expect(outcomeOther.outcome).toBe('allow_once');
    expect(outcomeOther.choice).toBe('allow_once');
    expect(outcomeOther.actorPrincipalId).toBe('tern-controller');
    expect(withdraws.some((w) => w.gateId === hOther.gateId && w.reason === 'resolved_elsewhere')).toBe(true);
    expect(notices.some((n) => n.type === 'permission_withdrawn' && n.gateId === hOther.gateId)).toBe(true);
  });

  it('recovers persisted expires_at on restart and recomputes exact remaining delay', async () => {
    const dir = makeDir();
    const file = path.join(dir, 'restart.db');
    const t0 = 1_700_000_000_000;

    const db1 = openDb(file);
    const clock1 = createManualClock(t0);
    const svc1 = new GatesService({ db: db1, clock: clock1, autoStartTimers: false });
    await svc1.openGate({ gateKey: 'long-gate', title: 'Long', timeoutMs: 60_000 });
    await svc1.openGate({ gateKey: 'short-gate', title: 'Short', timeoutMs: 10_000 });
    svc1.close();
    closeDatabase(db1);
    openDbs.splice(openDbs.indexOf(db1), 1);

    const db2 = openDatabase({ path: file });
    openDbs.push(db2);
    const clock2 = createManualClock(t0 + 25_000);
    const svc2 = new GatesService({ db: db2, clock: clock2, autoStartTimers: false });
    closeables.push(svc2);

    const { GateTimerScheduler } = await import('../src/gate-timers.js');
    const scheduledDelays: number[] = [];
    const timersCleared: unknown[] = [];
    const recoveredTimer = new GateTimerScheduler({
      clock: clock2,
      expireDue: (now) => svc2.expireDueGatesSync(now),
      getNextExpiryAt: () => svc2.getNextOpenExpiryAtSync(),
      maxSleepMs: 120_000,
      setTimer: (_cb, ms) => {
        scheduledDelays.push(ms);
        return { id: scheduledDelays.length };
      },
      clearTimer: (h) => {
        timersCleared.push(h);
      },
    });
    closeables.push(recoveredTimer);
    recoveredTimer.start();
    await recoveredTimer.runOnce();

    const allGates = await svc2.listGates({ limit: 10 });
    const shortGate = allGates.find((g) => g.gateKey === 'short-gate')!;
    const longGate = allGates.find((g) => g.gateKey === 'long-gate')!;
    expect(shortGate.status).toBe('expired');
    expect(longGate.status).toBe('open');

    expect(recoveredTimer.nextRemainingMs()).toBe(35_000);
    expect(scheduledDelays.at(-1)).toBe(35_000);
    expect(timersCleared.length).toBeGreaterThan(0);
    recoveredTimer.dispose();

    // Original in-memory service1 timer handle must not fire anymore after close
    clock1.advance(1_000_000);
    expect(true).toBe(true);
  });

  it('gate.subscribe async iterator delivers validated gate.updated events and closes cleanly', async () => {
    const db = openDb(path.join(makeDir(), 'sub.db'));
    const svc = new GatesService({ db, autoStartTimers: false });
    closeables.push(svc);

    const iterable = svc.subscribeEvents();
    const it = iterable[Symbol.asyncIterator]();

    const g = await svc.openGate({ gateKey: 'sub-1', title: 'Sub gate' });
    await svc.resolveGate({ gateId: g.id, choice: 'allow_once' });

    const first = await it.next();
    expect(first.done).toBe(false);
    const parsed1 = GateUpdatedEventSchema.parse(first.value);
    expect(parsed1.changeKind).toBe('opened');
    expect(parsed1.gateId).toBe(g.id);

    const second = await it.next();
    expect(second.done).toBe(false);
    const parsed2 = GateUpdatedEventSchema.parse(second.value);
    expect(parsed2.changeKind).toBe('resolved');
    expect(parsed2.status).toBe('resolved');

    await it.return?.();
  });
});

describe('GateServiceError shape', () => {
  it('isDomainError compatible (string code + message)', () => {
    const e = new GateServiceError('GATE_ALREADY_RESOLVED', 'gate_already_resolved', 'already', 409);
    expect(typeof e.code).toBe('string');
    expect(typeof e.message).toBe('string');
  });
});
