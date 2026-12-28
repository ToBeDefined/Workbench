import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import type { DatabaseSync } from 'node:sqlite';
import { afterEach, describe, expect, it } from 'vitest';
import { openDatabase, closeDatabase } from '@wb/storage/db';
import { runMigrations } from '@wb/storage/migrate';
import { inTransaction } from '@wb/storage/tx';
import { openArtifactStore } from '@wb/artifacts/cas';
import { registerContextTools, CONTEXT_TOOL_NAMES } from '../src/tools/register.js';
import type { ContextToolDef, ContextToolResult, ContextToolsDeps, ToolCallContextLike } from '../src/tools/capsule-tools.js';

const dirs: string[] = [];
const dbs: DatabaseSync[] = [];

afterEach(() => {
  while (dbs.length) {
    try { closeDatabase(dbs.pop()!); } catch {}
  }
  while (dirs.length) {
    try { fs.rmSync(dirs.pop()!, { recursive: true, force: true }); } catch {}
  }
});

/**
 * Local in-memory ToolRegistry double mirroring @wb/tool-gateway contract semantics
 * (requiredScopes check, bindingContext single-resource guard, Zod parse, handler normalization)
 * without importing across package layer boundaries from tests.
 */
class LocalToolRegistry {
  readonly defs = new Map<string, ContextToolDef>();

  register(def: ContextToolDef): void {
    if (this.defs.has(def.name)) throw new Error(`duplicate ${def.name}`);
    this.defs.set(def.name, def);
  }

  list(): string[] {
    return [...this.defs.keys()].sort();
  }

  async execute(name: string, rawArgs: unknown, ctxInput: Partial<ToolCallContextLike> & { callerScope: ToolCallContextLike['callerScope'] }): Promise<ContextToolResult> {
    const def = this.defs.get(name);
    if (!def) throw Object.assign(new Error(`tool not found: ${name}`), { code: 'TOOL_NOT_FOUND' });
    const scopes = new Set([...ctxInput.callerScope.scopes, ...(ctxInput.callerScope.grants ?? [])]);
    const isLocal = scopes.has('local:all');
    for (const rs of def.requiredScopes) {
      if (!scopes.has(rs) && !isLocal) {
        throw Object.assign(new Error(`missing scope ${rs}`), { code: 'FORBIDDEN' });
      }
    }
    const parsed = def.inputSchema.safeParse(rawArgs ?? {});
    if (!parsed.success) {
      throw Object.assign(new Error('invalid args'), { code: 'INVALID_INPUT', issues: parsed.error.issues });
    }
    const argsObj = parsed.data as Record<string, unknown>;
    const bc = ctxInput.bindingContext;
    if (bc?.threadId && typeof argsObj.threadId === 'string' && argsObj.threadId !== bc.threadId && !isLocal) {
      throw Object.assign(new Error('thread scope mismatch'), { code: 'FORBIDDEN' });
    }
    const ctx: ToolCallContextLike = {
      callerScope: ctxInput.callerScope,
      signal: ctxInput.signal ?? new AbortController().signal,
      reportProgress: ctxInput.reportProgress ?? (() => {}),
      auditId: ctxInput.auditId ?? 'test-audit',
      now: ctxInput.now ?? Date.now,
      ...(ctxInput.bindingContext !== undefined ? { bindingContext: ctxInput.bindingContext } : {}),
    };
    const out = await def.handler(parsed.data as never, ctx);
    if (typeof out === 'string') return { content: [{ type: 'text', text: out }] };
    return out;
  }

  /** Simulates MCP tools/call adapter boundary over the exact same tool definitions. */
  async mcpCallTool(name: string, args: Record<string, unknown>, ctxInput: Partial<ToolCallContextLike> & { callerScope: ToolCallContextLike['callerScope'] }) {
    const r = await this.execute(name, args, ctxInput);
    return {
      content: r.content.map((b) => ({ type: 'text', text: b.text })),
      isError: r.isError === true,
      ...(r.structuredContent !== undefined ? { structuredContent: r.structuredContent } : {}),
    };
  }
}

async function setup() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-ctx-tools-'));
  dirs.push(dir);
  const db = openDatabase(path.join(dir, 'wb.db'));
  runMigrations(db);
  dbs.push(db);
  const cas = await openArtifactStore({ casRoot: path.join(dir, 'cas'), db });
  return { dir, db, cas };
}

function seedThread(db: DatabaseSync, threadId: string, taskId: string, parentThreadId: string | null = null) {
  db.prepare('INSERT OR IGNORE INTO tasks (id, title, objective, status, autonomy_profile, budget_json, spec_json, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, 1, 1)').run(taskId, `Task ${taskId}`, 'obj', 'running', 'A2', '{}', '{}');
  db.prepare('INSERT INTO threads (id, task_id, parent_thread_id, created_at, updated_at) VALUES (?, ?, ?, 1, 1)').run(threadId, taskId, parentThreadId);
}

const OWNER_SCOPE = { principalId: 'owner', scopes: ['local:all', 'context:read', 'context:write'], kind: 'local-owner' as const, channelKind: 'uds-owner' as const };

describe('registerContextTools', () => {
  it('registers the 8 standard wb_* tools and wb_delegate only under coordinator scope', async () => {
    const { db } = await setup();
    const reg1 = new LocalToolRegistry();
    const names = registerContextTools(reg1, { db });
    expect(names.sort()).toEqual([...CONTEXT_TOOL_NAMES].sort());
    expect(reg1.list()).not.toContain('wb_delegate');

    const reg2 = new LocalToolRegistry();
    const names2 = registerContextTools(reg2, { db, coordinatorScope: true });
    expect(names2).toContain('wb_delegate');
    expect(reg2.list()).toContain('wb_delegate');

    const reg3 = new LocalToolRegistry();
    registerContextTools(reg3, { db, callerScope: { principalId: 'coord', scopes: ['context:delegate'] } });
    expect(reg3.list()).toContain('wb_delegate');

    // None of the tools allows writing "tests passed"
    expect(reg1.list()).not.toContain('wb_evidence_write');
    expect(reg1.list()).not.toContain('wb_test_pass');
    const evTool = reg1.defs.get('wb_evidence_query')!;
    expect(evTool.destructive).toBe(false);
  });

  it('denies cross-task threadId and artifactId access (both thrown guard and returned FORBIDDEN)', async () => {
    const { db, cas } = await setup();
    seedThread(db, 'th_taskA', 'taskA');
    seedThread(db, 'th_taskB', 'taskB');
    const reg = new LocalToolRegistry();
    registerContextTools(reg, { db, artifactStore: cas });

    // Foreign thread via unbound allowedThreadIds path -> returned FORBIDDEN result
    const deniedThread = await reg.execute(
      'wb_context_get',
      { threadId: 'th_taskB' },
      { callerScope: { principalId: 'agentA', scopes: ['context:read'] }, bindingContext: { allowedThreadIds: ['th_taskA'] } },
    );
    expect(deniedThread.isError).toBe(true);
    expect((deniedThread.details as { code: string }).code).toBe('FORBIDDEN');

    // Foreign thread conflicting with single bound thread -> FORBIDDEN guard throw
    await expect(
      reg.execute(
        'wb_event_query',
        { threadId: 'th_taskB' },
        { callerScope: { principalId: 'agentA', scopes: ['context:read'] }, bindingContext: { threadId: 'th_taskA' } },
      ),
    ).rejects.toMatchObject({ code: 'FORBIDDEN' });

    // Child thread of bound thread IS allowed (authorized task subtree)
    seedThread(db, 'th_childA', 'taskA', 'th_taskA');
    const childOk = await reg.execute(
      'wb_context_get',
      { threadId: 'th_childA' },
      { callerScope: { principalId: 'agentA', scopes: ['context:read'] }, bindingContext: { allowedThreadIds: ['th_taskA'] } },
    );
    expect(childOk.isError).toBe(false);

    // Artifact linked to another task's thread must be denied
    const putA = await cas.putStream(Buffer.from('secret of task A'), { mimeType: 'text/plain' });
    inTransaction(db, () => cas.linkArtifactsInTx(db, [putA.sha256], 'task', 'taskA'));
    const putB = await cas.putStream(Buffer.from('secret of task B'), { mimeType: 'text/plain' });
    inTransaction(db, () => cas.linkArtifactsInTx(db, [putB.sha256], 'task', 'taskB'));

    const ownArt = await reg.execute(
      'wb_artifact_read',
      { artifactId: putA.sha256 },
      { callerScope: { principalId: 'agentA', scopes: ['context:read'] }, bindingContext: { threadId: 'th_taskA' } },
    );
    expect(ownArt.isError).toBe(false);

    const foreignArt = await reg.execute(
      'wb_artifact_read',
      { artifactId: putB.sha256 },
      { callerScope: { principalId: 'agentA', scopes: ['context:read'] }, bindingContext: { threadId: 'th_taskA' } },
    );
    expect(foreignArt.isError).toBe(true);
    expect((foreignArt.details as { code: string }).code).toBe('FORBIDDEN');
  });

  it('wb_outcome_report validates declared outcomes, lists valid ones on failure, keeps attempt running, and dedupes pending reports', async () => {
    const { db } = await setup();
    seedThread(db, 'th_out', 'task_out');
    db.prepare(
      `INSERT INTO work_units (id, task_id, title, kind, status, depends_on_json, spec_json, created_at, updated_at)
       VALUES ('wu_1', 'task_out', 'Build feature', 'impl', 'running', '[]', ?, 1, 1)`,
    ).run(JSON.stringify({ allowedOutcomes: ['completed', 'needs_repair', 'blocked'] }));
    // Insert an attempt-like tracking row via work_units.status and check unchanged after invalid/valid reports
    const hookCalls: string[] = [];
    const reg = new LocalToolRegistry();
    registerContextTools(reg, {
      db,
      onOutcomeReported: (rep) => {
        hookCalls.push(rep.reportId);
      },
    });
    const ctxIn = { callerScope: { principalId: 'agent', scopes: ['context:write'] }, bindingContext: { threadId: 'th_out' } };

    const bad = await reg.execute(
      'wb_outcome_report',
      { attemptId: 'att_1', workUnitId: 'wu_1', outcome: 'tests_passed', summary: 'trust me' },
      ctxIn,
    );
    expect(bad.isError).toBe(true);
    expect((bad.details as { code: string }).code).toBe('INVALID_OUTCOME');
    expect((bad.details as { allowedOutcomes: string[] }).allowedOutcomes).toEqual(['completed', 'needs_repair', 'blocked']);
    expect(hookCalls).toHaveLength(0);

    const wuBefore = db.prepare('SELECT status, outcome FROM work_units WHERE id = ?').get('wu_1') as { status: string; outcome: string | null };
    expect(wuBefore.status).toBe('running');
    expect(wuBefore.outcome).toBeNull();

    const r1 = await reg.execute(
      'wb_outcome_report',
      { attemptId: 'att_1', workUnitId: 'wu_1', outcome: 'completed', summary: 'implemented feature', outcomeReportKey: 'k1' },
      ctxIn,
    );
    expect(r1.isError).toBe(false);
    const r2 = await reg.execute(
      'wb_outcome_report',
      { attemptId: 'att_1', workUnitId: 'wu_1', outcome: 'completed', summary: 'implemented feature (retry)', outcomeReportKey: 'k1' },
      ctxIn,
    );
    expect(r2.isError).toBe(false);
    expect((r2.details as { reportId: string }).reportId).toBe((r1.details as { reportId: string }).reportId);
    expect(r2.details).toEqual(r1.details);
    expect(hookCalls).toHaveLength(1);

    const wuAfter = db.prepare('SELECT status, outcome FROM work_units WHERE id = ?').get('wu_1') as { status: string; outcome: string | null };
    expect(wuAfter.status).toBe('running');
    expect(wuAfter.outcome).toBeNull();
  });

  it('wb_artifact_read never exceeds byteBudget and supports pagination; evidence query is read-only', async () => {
    const { db, cas } = await setup();
    seedThread(db, 'th_art', 'task_art');
    const text = '0123456789'.repeat(500) + '中文尾部测试'.repeat(100);
    const put = await cas.putStream(Buffer.from(text, 'utf8'), { mimeType: 'text/plain; charset=utf-8' });
    inTransaction(db, () => cas.linkArtifactsInTx(db, [put.sha256], 'task', 'task_art'));
    const reg = new LocalToolRegistry();
    registerContextTools(reg, { db, artifactStore: cas });

    const r1 = await reg.execute('wb_artifact_read', { artifactId: put.sha256, byteBudget: 1024 }, { callerScope: OWNER_SCOPE });
    expect(r1.isError).toBe(false);
    const d1 = r1.details as { text: string; returnedBytes: number; nextByteOffset: number };
    expect(Buffer.byteLength(d1.text, 'utf8')).toBeLessThanOrEqual(1024);
    expect(d1.returnedBytes).toBeLessThanOrEqual(1024);

    const r2 = await reg.execute('wb_artifact_read', { artifactId: put.sha256, byteOffset: d1.nextByteOffset, byteBudget: 700 }, { callerScope: OWNER_SCOPE });
    const d2 = r2.details as { text: string; returnedBytes: number };
    expect(d2.returnedBytes).toBeLessThanOrEqual(700);
    expect(d2.text).toBe(text.slice(d1.nextByteOffset, d1.nextByteOffset + 700));

    // Evidence query cannot write anything: calling twice with pass-like args rejected by strict schema or read-only
    const evBefore = (db.prepare('SELECT COUNT(*) as c FROM events').get() as { c: number }).c;
    const ev1 = await reg.execute('wb_evidence_query', { threadId: 'th_art' }, { callerScope: OWNER_SCOPE });
    expect(ev1.isError).toBe(false);
    await expect(reg.execute('wb_evidence_query', { threadId: 'th_art', verdict: 'pass' }, { callerScope: OWNER_SCOPE })).rejects.toMatchObject({ code: 'INVALID_INPUT' });
    const evAfter = (db.prepare('SELECT COUNT(*) as c FROM events').get() as { c: number }).c;
    expect(evAfter).toBe(evBefore);
  });

  it('plan/decision/hypothesis/event tools work with provenance and cursors, and MCP vs omp host-tool calls return semantically equivalent results', async () => {
    const { db, cas } = await setup();
    seedThread(db, 'th_eq', 'task_eq');
    const proposedPlans: string[] = [];
    const deps: ContextToolsDeps = {
      db,
      artifactStore: cas,
      onPlanProposed: (p) => {
        proposedPlans.push(p.planId);
      },
    };
    const reg = new LocalToolRegistry();
    registerContextTools(reg, deps);
    const ctxIn = { callerScope: { principalId: 'writer1', scopes: ['context:read', 'context:write'] }, bindingContext: { threadId: 'th_eq' } };

    // Plan propose
    const plan = await reg.execute('wb_plan_propose', { summary: 'Implement X', steps: ['step 1', 'step 2'] }, ctxIn);
    expect(plan.isError).toBe(false);
    expect(proposedPlans).toHaveLength(1);

    // ADR + hypothesis
    const adr = await reg.execute('wb_decision_record', { title: 'Use CAS', decision: 'store blobs by sha256', rationale: 'dedupe and integrity' }, ctxIn);
    expect(adr.isError).toBe(false);
    const hyp = await reg.execute('wb_hypothesis_note', { statement: 'Cache invalidation causes flake' }, ctxIn);
    expect(hyp.isError).toBe(false);
    const hypId = (hyp.details as { hypothesisId: string }).hypothesisId;
    const hypUpd = await reg.execute('wb_hypothesis_note', { hypothesisId: hypId, status: 'ruled_out', note: 'not root cause' }, ctxIn);
    expect(hypUpd.isError).toBe(false);

    // Seed event and query cursor
    db.prepare(
      `INSERT INTO events (event_id, epoch, thread_id, type, schema_version, occurred_at, payload_json) VALUES ('ev_eq_1', 'default', 'th_eq', 'custom_note', 1, 123, '{"k":"v"}')`,
    ).run();

    // Same tool inputs via omp host tool execution vs MCP tools/call boundary -> semantic equivalence
    for (const [name, args] of [
      ['wb_context_get', {}],
      ['wb_event_query', { afterSeq: 0, limit: 10 }],
      ['wb_evidence_query', {}],
      ['wb_outcome_report', { attemptId: 'att_eq', outcome: 'completed', summary: 'done slice', outcomeReportKey: 'eq-1' }],
    ] as Array<[string, Record<string, unknown>]>) {
      const hostRes = await reg.execute(name, args, ctxIn);
      const mcpRes = await reg.mcpCallTool(name, args, ctxIn);
      expect(mcpRes.isError).toBe(hostRes.isError);
      expect(mcpRes.content.map((c) => c.text)).toEqual(hostRes.content.map((b) => b.text));
      expect(mcpRes.structuredContent).toEqual(hostRes.structuredContent);
    }
  });
});
