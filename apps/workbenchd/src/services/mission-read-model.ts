export interface MissionRunServiceLike {
  listTasks(req: { status?: string; limit: number }): { tasks: Array<unknown> };
  getTask(req: { taskId: string }): { task: unknown; recentRuns: Array<unknown>; openGates: Array<unknown> };
  getKernelOpenGatesMerged(): Array<Record<string, unknown>>;
  getAutonomyLedgerSnapshot(taskId: string): Record<string, unknown>;
  readonly autonomySupervisorStats: { activeSupervisions: number; activeVerificationJobs: number };
}

export interface MissionGatesLike {
  listGatesSync(query: { status?: string; limit: number }): Array<Record<string, unknown>>;
}

export interface MissionReadModelDeps {
  runService: MissionRunServiceLike;
  gatesService?: MissionGatesLike | undefined;
  poolList?: ((req: Record<string, unknown>) => unknown | Promise<unknown>) | undefined;
  deviceList?: (() => unknown | Promise<unknown>) | undefined;
}

function asRecords(arr: Array<unknown>): Array<Record<string, unknown>> {
  return arr.map((x) => asRecord(x));
}

function asRecord(v: unknown): Record<string, unknown> {
  return v && typeof v === 'object' && !Array.isArray(v) ? (v as Record<string, unknown>) : {};
}

function inferMode(task: Record<string, unknown>): 'autonomy' | 'workflow' | 'session' {
  const spec = asRecord(task.spec);
  const meta = asRecord(spec.metadata ?? task.metadata);
  const m = meta.launchMode;
  if (m === 'workflow' || m === 'session' || m === 'autonomy') return m;
  const labels = Array.isArray(task.labels) ? task.labels : (Array.isArray(spec.labels) ? spec.labels : []);
  if (labels.includes('workflow')) return 'workflow';
  if (labels.includes('session')) return 'session';
  return 'autonomy';
}

function phaseTextForStatus(status: string): string {
  switch (status) {
    case 'running': return '自主执行中';
    case 'planning': return '方案规划中';
    case 'verifying': return 'Core 独立验收中';
    case 'waiting_human': return '等待人工裁决';
    case 'paused_human': return '已暂停待人工介入';
    case 'ready': return '就绪待启动';
    case 'done': return '已验收完成';
    case 'failed': return '验收未过（终态）';
    case 'stagnated': return '停滞待干预';
    case 'budget_exhausted': return '预算耗尽';
    case 'cancelled': return '已取消';
    default: return status || '未知状态';
  }
}

function gateIdOf(g: Record<string, unknown>): string {
  return String(g.id ?? g.gateId ?? '');
}

function mergeOpenGates(sqlGates: Array<Record<string, unknown>>, kernelGates: Array<Record<string, unknown>>, taskId?: string): Array<Record<string, unknown>> {
  const map = new Map<string, Record<string, unknown>>();
  for (const g of sqlGates) {
    const id = gateIdOf(g);
    if (!id) continue;
    if (taskId !== undefined && g.taskId !== undefined && g.taskId !== null && String(g.taskId) !== taskId) continue;
    map.set(id, { ...g, id, gateId: id });
  }
  for (const kg of kernelGates) {
    const id = gateIdOf(kg);
    if (!id) continue;
    const kid = kg.taskId !== undefined && kg.taskId !== null ? String(kg.taskId) : undefined;
    if (taskId !== undefined && kid !== undefined && kid !== taskId) continue;
    const prev = map.get(id) ?? { id, gateId: id, status: 'open', choices: ['Approve', 'Deny'], openedAt: kg.openedAt };
    const merged: Record<string, unknown> = { ...prev };
    if (typeof kg.title === 'string' && (prev.title === undefined || prev.title === '')) merged.title = kg.title;
    if (prev.choices === undefined || (Array.isArray(prev.choices) && prev.choices.length === 0)) {
      if (Array.isArray(kg.choices) && kg.choices.length > 0) merged.choices = kg.choices;
    }
    if (typeof kg.actionDigest === 'string' && kg.actionDigest.length > 0) {
      merged.actionDigest = kg.actionDigest;
    }
    merged.revision = kg.revision ?? prev.revision ?? 1;
    map.set(id, merged);
  }
  const out = [...map.values()];
  out.sort((a, b) => Number(b.openedAt ?? 0) - Number(a.openedAt ?? 0));
  return out;
}

function severityRank(s: string): number {
  if (s === 'critical') return 0;
  if (s === 'high') return 1;
  if (s === 'medium') return 2;
  return 3;
}

function extractSlots(res: unknown): Array<Record<string, unknown>> {
  if (Array.isArray(res)) return res as Array<Record<string, unknown>>;
  const r = asRecord(res);
  if (Array.isArray(r.slots)) return r.slots as Array<Record<string, unknown>>;
  if (Array.isArray(r.items)) return r.items as Array<Record<string, unknown>>;
  return [];
}

export function createMissionReadModel(deps: MissionReadModelDeps) {
  const { runService, gatesService } = deps;

  function buildOpenGates(taskId?: string): Array<Record<string, unknown>> {
    let sqlOpen: Array<Record<string, unknown>> = [];
    if (gatesService && typeof gatesService.listGatesSync === 'function') {
      try { sqlOpen = gatesService.listGatesSync({ status: 'open', limit: 300 }); } catch { sqlOpen = []; }
    }
    const kernelOpen = runService.getKernelOpenGatesMerged();
    return mergeOpenGates(sqlOpen, kernelOpen, taskId);
  }

  async function readPoolSlots(): Promise<Array<Record<string, unknown>>> {
    if (!deps.poolList) return [];
    try {
      const res = await deps.poolList({ all: true });
      return extractSlots(res);
    } catch {
      return [];
    }
  }

  return {
    async overview(opts: { limit?: number } = {}): Promise<Record<string, unknown>> {
      const limit = opts.limit ?? 100;
      const raw = runService.listTasks({ limit });
      const tasks = asRecords(raw.tasks);
      const openGates = buildOpenGates();
      const gatesByTask = new Map<string, number>();
      for (const g of openGates) {
        if (g.taskId !== undefined && g.taskId !== null) {
          const k = String(g.taskId);
          gatesByTask.set(k, (gatesByTask.get(k) ?? 0) + 1);
        }
      }

      const missions: Array<Record<string, unknown>> = [];
      const attention: Array<Record<string, unknown>> = [];
      for (const g of openGates) {
        const risk = String(g.riskClass ?? 'medium').toLowerCase();
        const sev = risk === 'high' || risk === 'critical' || risk === 'a4' ? 'high' : (risk === 'low' || risk === 'a0' || risk === 'a1' ? 'low' : 'medium');
        attention.push({
          id: `gate:${gateIdOf(g)}`,
          kind: 'gate',
          severity: sev,
          taskId: g.taskId ?? null,
          gateId: gateIdOf(g),
          runId: g.runId ?? null,
          title: String(g.title ?? '需要审批'),
          summary: String(g.summary ?? ''),
          riskClass: g.riskClass ?? null,
          choices: Array.isArray(g.choices) ? g.choices : [],
          revision: g.revision ?? 1,
          ...(typeof g.actionDigest === 'string' && g.actionDigest.length > 0 ? { actionDigest: g.actionDigest } : {}),
          openedAt: Number(g.openedAt ?? 0),
        });
      }

      const taskHypStats = new Map<string, { total: number; rejected: number }>();
      for (const t of tasks) {
        const id = String(t.id);
        const status = String(t.status ?? 'ready');
        const mode = inferMode(t);
        const spec = asRecord(t.spec);
        const cwd = (typeof t.cwd === 'string' && t.cwd) ? t.cwd : (typeof spec.cwd === 'string' ? spec.cwd : null);
        const lg = ledgerSummarySafe(runService, id);
        taskHypStats.set(id, lg.hyp);
        const activeRunId = lg.activeRunId;

        missions.push({
          id,
          taskId: id,
          title: String(t.title ?? id),
          objective: String(t.objective ?? spec.objective ?? ''),
          status,
          phaseText: phaseTextForStatus(status),
          mode,
          activeRunId,
          openGateCount: gatesByTask.get(id) ?? 0,
          hypotheses: lg.hyp,
          planVersion: lg.planVersion,
          cwd,
          workspaceMode: String(asRecord(spec.metadata).isolationMode ?? 'auto'),
          updatedAt: t.updatedAt ?? 0,
          createdAt: t.createdAt ?? 0,
        });

        const openGateCount = gatesByTask.get(id) ?? 0;
        if (status === 'paused_human' || status === 'waiting_human' || status === 'stagnated' || status === 'budget_exhausted') {
          const kind = status === 'stagnated' ? 'stagnation' : (status === 'budget_exhausted' ? 'budget' : 'infra_paused');
          if (!(kind === 'infra_paused' && openGateCount > 0)) {
            attention.push({
              id: `${kind}:${id}`,
              kind,
              severity: kind === 'stagnation' || kind === 'budget' ? 'high' : 'medium',
              taskId: id,
              title: `${phaseTextForStatus(status)}：${String(t.title ?? id)}`,
              summary: String(t.objective ?? ''),
              openedAt: Number(t.updatedAt ?? 0),
            });
          }
        }
      }

      attention.sort((a, b) => {
        const sr = severityRank(String(a.severity)) - severityRank(String(b.severity));
        if (sr !== 0) return sr;
        return Number(a.openedAt ?? 0) - Number(b.openedAt ?? 0);
      });

      const slots = await readPoolSlots();
      const poolSummary: Record<string, unknown> = { available: Boolean(deps.poolList), totalSlots: slots.length, byState: {} as Record<string, number> };
      const byState = poolSummary.byState as Record<string, number>;
      for (const s of slots) {
        const st = String(s.state ?? s.status ?? 'unknown');
        byState[st] = (byState[st] ?? 0) + 1;
      }

      return {
        generatedAt: Date.now(),
        attention: { total: attention.length, items: attention },
        missions,
        poolSummary,
        supervisor: {
          activeSupervisions: runService.autonomySupervisorStats.activeSupervisions,
          activeVerificationJobs: runService.autonomySupervisorStats.activeVerificationJobs,
        },
      };
    },

    mission(taskId: string): Record<string, unknown> {
      const detail = runService.getTask({ taskId });
      const taskObj = asRecord(detail.task);
      const recentRuns = asRecords(detail.recentRuns);
      const openGates = mergeOpenGates(asRecords(detail.openGates), runService.getKernelOpenGatesMerged(), taskId);
      const ledger = runService.getAutonomyLedgerSnapshot(taskId);
      const verifications = recentRuns.map((r) => ({
        runId: r.id ?? r.runId ?? null,
        status: r.status ?? null,
        verification: r.verification ?? null,
        checkpointTreeHash: r.checkpointTreeHash ?? null,
        startedAt: r.startedAt ?? null,
        endedAt: r.endedAt ?? null,
      }));
      return {
        task: taskObj,
        mode: inferMode(taskObj),
        phaseText: phaseTextForStatus(String(taskObj.status ?? '')),
        openGates,
        recentRuns,
        runs: recentRuns,
        verifications,
        activeRunId: ledger.activeRunId ?? null,
        plan: ledger.plan ?? null,
        workUnits: ledger.workUnits ?? [],
        hypotheses: ledger.hypotheses ?? [],
        decisions: ledger.decisions ?? [],
        budget: ledger.budget ?? null,
        bindings: ledger.bindings ?? [],
        steerQueue: ledger.steerQueue ?? { queuedCount: 0, turnInFlight: false },
      };
    },

    async resources(): Promise<Record<string, unknown>> {
      const poolSlots = await readPoolSlots();
      let devices: unknown[] = [];
      if (deps.deviceList) {
        try {
          const d = await deps.deviceList();
          devices = Array.isArray(d) ? d : (Array.isArray(asRecord(d).devices) ? (asRecord(d).devices as unknown[]) : []);
        } catch {
          devices = [];
        }
      }
      return { poolSlots, devices };
    },
  };
}

function ledgerSummarySafe(rs: MissionRunServiceLike, taskId: string): { activeRunId: string | null; hyp: { total: number; rejected: number }; planVersion: number | null } {
  try {
    const l = rs.getAutonomyLedgerSnapshot(taskId);
    const hyps = Array.isArray(l.hypotheses) ? l.hypotheses : [];
    let rejected = 0;
    for (const h of hyps) {
      if (asRecord(h).status === 'rejected') rejected += 1;
    }
    const plan = l.plan ? asRecord(l.plan) : null;
    return {
      activeRunId: l.activeRunId !== undefined && l.activeRunId !== null ? String(l.activeRunId) : null,
      hyp: { total: hyps.length, rejected },
      planVersion: plan && typeof plan.planVersion === 'number' ? plan.planVersion : null,
    };
  } catch {
    return { activeRunId: null, hyp: { total: 0, rejected: 0 }, planVersion: null };
  }
}
