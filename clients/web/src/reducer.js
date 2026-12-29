export const MAX_SEEN_EVENT_IDS = 512;

const VALID_TABS = new Set(['gates', 'tasks', 'task-detail', 'new-task']);

export function createInitialState() {
  return {
    session: {
      status: 'unpaired',
      principalId: null,
      accountId: null,
      scopes: [],
      csrfToken: null,
      error: null,
    },
    activeTab: 'gates',
    gates: [],
    gatesStatus: 'idle',
    gatesError: null,
    gateFilter: 'all',
    tasks: [],
    tasksStatus: 'idle',
    tasksError: null,
    taskFilter: { status: 'all', query: '' },
    selectedTaskId: null,
    taskDetail: { status: 'idle', task: null, evidence: [], error: null },
    newTaskDraft: { goal: '', projectRef: '', maxCostUsd: '', maxTurns: '' },
    submittingTask: false,
    newTaskError: null,
    pendingGateIds: {},
    conflictGateIds: {},
    lastActionMessage: null,
    needsGateRefresh: false,
    sse: { status: 'disconnected', lastEventId: null, error: null },
    seenEventIds: [],
    notifications: [],
  };
}

function updateGateInList(gates, gateId, updater) {
  let changed = false;
  const next = gates.map((g) => {
    const id = g && (g.id ?? g.gateId);
    if (String(id) !== String(gateId)) return g;
    changed = true;
    return updater(g);
  });
  return changed ? next : gates;
}

function normalizeSse(action) {
  const rawPayload = action.data ?? action.payload ?? action.event ?? {};
  const payload = rawPayload && typeof rawPayload === 'object' ? rawPayload : { value: rawPayload };
  const rawId = action.eventId ?? action.lastEventId ?? payload.eventId ?? payload.id ?? null;
  const eventId = rawId === null || rawId === undefined || rawId === '' ? null : String(rawId);
  const innerType = String(
    (action.eventType && action.eventType !== 'message' ? action.eventType : null)
      ?? payload.type
      ?? payload.eventType
      ?? action.eventType
      ?? 'event'
  );
  return { payload, eventId, innerType };
}

function applySseEvent(state, action) {
  const { payload, eventId, innerType } = normalizeSse(action);
  if (eventId !== null && state.seenEventIds.includes(eventId)) {
    return state;
  }

  const seenEventIds = eventId !== null
    ? [...state.seenEventIds.filter((id) => id !== eventId), eventId].slice(-MAX_SEEN_EVENT_IDS)
    : state.seenEventIds;

  let gates = state.gates;
  let tasks = state.tasks;
  let taskDetail = state.taskDetail;
  const notifications = [...state.notifications];

  const pushNotification = (n) => {
    notifications.push({ id: eventId ?? `local-${notifications.length + 1}`, type: innerType, ...n });
    if (notifications.length > 100) notifications.splice(0, notifications.length - 100);
  };

  const lowerType = innerType.toLowerCase();

  if (lowerType === 'gate_resolved' || lowerType === 'gate.updated' || lowerType === 'gate.created') {
    const gateObj = payload.gate && typeof payload.gate === 'object' ? payload.gate : payload;
    const gateId = String(gateObj.gateId ?? gateObj.id ?? payload.gateId ?? '');
    if (gateId) {
      const nextStatus = gateObj.status ?? (lowerType === 'gate_resolved' ? 'resolved' : undefined);
      const exists = gates.some((g) => String(g && (g.id ?? g.gateId)) === gateId);
      if (exists) {
        gates = updateGateInList(gates, gateId, (g) => ({
          ...g,
          ...gateObj,
          id: g.id ?? gateId,
          ...(nextStatus ? { status: nextStatus } : {}),
        }));
      } else {
        gates = [{ ...gateObj, id: gateObj.id ?? gateId, status: nextStatus ?? 'open' }, ...gates];
      }
      pushNotification({ gateId, message: `审批门 ${gateId} 已更新为 ${nextStatus ?? '最新'}`, at: action.receivedAt ?? null });
    }
  } else if (lowerType.startsWith('task') || lowerType.includes('task_') || lowerType === 'evidence_added') {
    const taskObj = payload.task && typeof payload.task === 'object' ? payload.task : payload;
    const taskId = taskObj.taskId ?? taskObj.id ?? payload.taskId;
    if (taskId !== undefined && taskId !== null && lowerType !== 'evidence_added') {
      const tid = String(taskId);
      const status = taskObj.status ?? (lowerType === 'task_completed' ? 'completed' : undefined);
      const exists = tasks.some((t) => String(t && (t.id ?? t.taskId)) === tid);
      if (exists) {
        tasks = tasks.map((t) => (String(t && (t.id ?? t.taskId)) === tid ? { ...t, ...taskObj, status: status ?? t.status } : t));
      } else if (lowerType === 'task_created' || lowerType === 'task.created' || status) {
        tasks = [{ ...taskObj, id: taskObj.id ?? tid, ...(status ? { status } : {}) }, ...tasks];
      }
      if (state.selectedTaskId === tid && taskDetail.task) {
        taskDetail = { ...taskDetail, task: { ...taskDetail.task, ...taskObj, ...(status ? { status } : {}) } };
      }
      pushNotification({ taskId: tid, message: `任务 ${tid} 更新${status ? `：${status}` : ''}`, at: action.receivedAt ?? null });
    }
    if (lowerType === 'evidence_added' || payload.evidence || Array.isArray(payload.items)) {
      const items = Array.isArray(payload.items) ? payload.items : Array.isArray(payload.evidence) ? payload.evidence : [payload.evidence ?? payload];
      const targetTaskId = taskId !== undefined && taskId !== null ? String(taskId) : state.selectedTaskId;
      if (targetTaskId && String(state.selectedTaskId) === targetTaskId) {
        const existing = taskDetail.evidence;
        const merged = [...existing];
        for (const item of items) {
          if (!item || typeof item !== 'object') continue;
          const itemId = item.id ?? item.evidenceId ?? JSON.stringify(item);
          if (!merged.some((m) => String(m.id ?? m.evidenceId ?? JSON.stringify(m)) === String(itemId))) {
            merged.push(item);
          }
        }
        taskDetail = { ...taskDetail, evidence: merged };
      }
    }
  } else {
    pushNotification({ message: String(payload.summary ?? payload.message ?? innerType), at: action.receivedAt ?? null });
  }

  return {
    ...state,
    gates,
    tasks,
    taskDetail,
    notifications,
    seenEventIds,
    needsGateRefresh: true,
    sse: { ...state.sse, lastEventId: eventId !== null ? eventId : state.sse.lastEventId },
  };
}

export function selectFilteredGates(state) {
  const filter = state.gateFilter || 'all';
  const list = Array.isArray(state.gates) ? state.gates : [];
  return list.filter((g) => {
    const status = String(g.status || 'open').toLowerCase();
    const risk = String(g.riskLevel ?? g.riskClass ?? '').toLowerCase();
    if (filter === 'open') return status === 'open' || status === 'pending';
    if (filter === 'resolved') return status !== 'open' && status !== 'pending';
    if (filter === 'high') return risk === 'high' || risk === 'a4';
    return true;
  });
}

export function selectFilteredTasks(state) {
  const filter = (state.taskFilter && state.taskFilter.status) || 'all';
  const query = ((state.taskFilter && state.taskFilter.query) || '').trim().toLowerCase();
  const list = Array.isArray(state.tasks) ? state.tasks : [];
  return list.filter((t) => {
    const status = String(t.status || 'unknown').toLowerCase();
    if (filter !== 'all' && status !== filter.toLowerCase()) return false;
    if (!query) return true;
    const hay = `${t.title || ''} ${t.goal || ''} ${t.id || t.taskId || ''} ${status}`.toLowerCase();
    return hay.includes(query);
  });
}

export function reducer(state = createInitialState(), action = {}) {
  const type = action && typeof action.type === 'string' ? action.type : '';

  switch (type) {
    case 'session/exchange_start':
      return { ...state, session: { ...state.session, status: 'exchanging', error: null } };

    case 'session/exchange_ok':
      return {
        ...state,
        session: {
          status: 'ready',
          principalId: action.principalId ?? null,
          accountId: action.accountId ?? state.session.accountId ?? null,
          scopes: Array.isArray(action.scopes) ? [...action.scopes] : [],
          csrfToken: action.csrfToken ?? null,
          error: null,
        },
        needsGateRefresh: false,
      };

    case 'session/exchange_error':
      return {
        ...state,
        session: {
          ...state.session,
          status: 'error',
          csrfToken: null,
          error: typeof action.error === 'string' && action.error ? action.error : '配对链接无效或已过期，请重新生成审批链接',
        },
      };

    case 'session/ready_from_cookie':
      return { ...state, session: { ...state.session, status: 'ready', error: null } };

    case 'tab/set': {
      const tab = VALID_TABS.has(action.tab) ? action.tab : 'gates';
      return { ...state, activeTab: tab };
    }

    case 'sse/status':
      return {
        ...state,
        sse: {
          ...state.sse,
          status: action.status || 'disconnected',
          error: typeof action.error === 'string' ? action.error : null,
        },
      };

    case 'sse/event':
      return applySseEvent(state, action);

    case 'gates/load_start':
      return { ...state, gatesStatus: 'loading', gatesError: null };

    case 'gates/load_ok': {
      const list = Array.isArray(action.gates)
        ? action.gates
        : action.gates && Array.isArray(action.gates.gates)
          ? action.gates.gates
          : [];
      return { ...state, gates: list, gatesStatus: 'ready', gatesError: null, needsGateRefresh: false };
    }

    case 'gates/load_error':
      return {
        ...state,
        gatesStatus: 'error',
        gatesError: typeof action.error === 'string' ? action.error : '加载审批列表失败',
      };

    case 'gates/filter':
      return { ...state, gateFilter: typeof action.filter === 'string' ? action.filter : 'all' };

    case 'tasks/load_start':
      return { ...state, tasksStatus: 'loading', tasksError: null };

    case 'tasks/load_ok': {
      const list = Array.isArray(action.tasks)
        ? action.tasks
        : action.tasks && Array.isArray(action.tasks.tasks)
          ? action.tasks.tasks
          : [];
      return { ...state, tasks: list, tasksStatus: 'ready', tasksError: null };
    }

    case 'tasks/load_error':
      return {
        ...state,
        tasksStatus: 'error',
        tasksError: typeof action.error === 'string' ? action.error : '加载任务列表失败',
      };

    case 'tasks/filter':
      return {
        ...state,
        taskFilter: {
          status: action.status !== undefined ? String(action.status) : state.taskFilter.status,
          query: action.query !== undefined ? String(action.query) : state.taskFilter.query,
        },
      };

    case 'task/select':
      return {
        ...state,
        activeTab: 'task-detail',
        selectedTaskId: String(action.taskId),
        taskDetail: { status: 'loading', task: null, evidence: [], error: null },
      };

    case 'task/detail_start':
      return { ...state, taskDetail: { ...state.taskDetail, status: 'loading', error: null } };

    case 'task/detail_ok': {
      const task = action.task ?? null;
      const evidence = Array.isArray(action.evidence) ? action.evidence : [];
      return {
        ...state,
        taskDetail: { status: 'ready', task, evidence, error: null },
      };
    }

    case 'task/detail_error':
      return {
        ...state,
        taskDetail: { ...state.taskDetail, status: 'error', error: typeof action.error === 'string' ? action.error : '加载任务详情失败' },
      };

    case 'new_task/update':
      return {
        ...state,
        newTaskDraft: {
          ...state.newTaskDraft,
          ...(action.field ? { [action.field]: action.value } : {}),
          ...(action.patch && typeof action.patch === 'object' ? action.patch : {}),
        },
        newTaskError: null,
      };

    case 'task/create_start':
      return { ...state, submittingTask: true, newTaskError: null };

    case 'task/create_ok': {
      const created = action.task && typeof action.task === 'object' ? action.task : null;
      const tasks = created ? [created, ...state.tasks] : state.tasks;
      return {
        ...state,
        tasks,
        submittingTask: false,
        newTaskError: null,
        newTaskDraft: { goal: '', projectRef: state.newTaskDraft.projectRef, maxCostUsd: '', maxTurns: '' },
        lastActionMessage: '任务已提交',
        activeTab: created && (created.id ?? created.taskId) ? 'tasks' : state.activeTab,
      };
    }

    case 'task/create_error':
      return {
        ...state,
        submittingTask: false,
        newTaskError: typeof action.error === 'string' ? action.error : '新建任务失败',
      };

    case 'gate/resolve_start':
      return {
        ...state,
        pendingGateIds: { ...state.pendingGateIds, [String(action.gateId)]: true },
        lastActionMessage: null,
      };

    case 'gate/resolve_ok': {
      const gateId = String(action.gateId);
      const nextPending = { ...state.pendingGateIds };
      delete nextPending[gateId];
      const nextConflict = { ...state.conflictGateIds };
      delete nextConflict[gateId];
      const updatedGate = action.result && typeof action.result === 'object' ? action.result.gate : null;
      const nextGates = updateGateInList(state.gates, gateId, (g) => {
        const patch = {};
        if (updatedGate && typeof updatedGate === 'object') Object.assign(patch, updatedGate);
        if (action.result && typeof action.result.status === 'string') patch.status = action.result.status;
        if (!patch.status) patch.status = 'resolved';
        return { ...g, ...patch };
      });
      return {
        ...state,
        gates: nextGates,
        pendingGateIds: nextPending,
        conflictGateIds: nextConflict,
        lastActionMessage: `Gate ${gateId} 已提交审批`,
      };
    }

    case 'gate/resolve_conflict': {
      const gateId = String(action.gateId);
      const nextPending = { ...state.pendingGateIds };
      delete nextPending[gateId];
      return {
        ...state,
        pendingGateIds: nextPending,
        conflictGateIds: { ...state.conflictGateIds, [gateId]: true },
        lastActionMessage: action.message || '该审批已被其他端处理，正在刷新状态',
        needsGateRefresh: true,
      };
    }

    case 'gate/resolve_error': {
      const gateId = String(action.gateId);
      const nextPending = { ...state.pendingGateIds };
      delete nextPending[gateId];
      return {
        ...state,
        pendingGateIds: nextPending,
        lastActionMessage: typeof action.error === 'string' ? action.error : '审批提交失败',
      };
    }

    default:
      return state;
  }
}

export default reducer;
