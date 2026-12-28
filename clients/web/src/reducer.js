export function createInitialState() {
  return {
    session: {
      status: 'unpaired',
      principalId: null,
      scopes: [],
      csrfToken: null,
      error: null,
    },
    activeTab: 'gates',
    gates: [],
    gatesStatus: 'idle',
    gatesError: null,
    tasks: [],
    tasksStatus: 'idle',
    pendingGateIds: {},
    lastActionMessage: null,
    needsGateRefresh: false,
  };
}

function updateGateInList(gates, gateId, updater) {
  let changed = false;
  const next = gates.map((g) => {
    const id = g && (g.id ?? g.gateId);
    if (id !== gateId) return g;
    changed = true;
    return updater(g);
  });
  return changed ? next : gates;
}

export function reducer(state = createInitialState(), action = {}) {
  const type = action && typeof action.type === 'string' ? action.type : '';

  switch (type) {
    case 'session/exchange_start':
      return {
        ...state,
        session: { ...state.session, status: 'exchanging', error: null },
      };

    case 'session/exchange_ok':
      return {
        ...state,
        session: {
          status: 'ready',
          principalId: action.principalId ?? null,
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
      return {
        ...state,
        session: { ...state.session, status: 'ready', error: null },
      };

    case 'tab/set': {
      const tab = action.tab === 'tasks' ? 'tasks' : 'gates';
      return { ...state, activeTab: tab };
    }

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

    case 'tasks/load_start':
      return { ...state, tasksStatus: 'loading' };

    case 'tasks/load_ok': {
      const list = Array.isArray(action.tasks)
        ? action.tasks
        : action.tasks && Array.isArray(action.tasks.tasks)
          ? action.tasks.tasks
          : [];
      return { ...state, tasks: list, tasksStatus: 'ready' };
    }

    case 'tasks/load_error':
      return { ...state, tasksStatus: 'error' };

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
      const updatedGate = action.result && typeof action.result === 'object' ? action.result.gate : null;
      const nextGates = updateGateInList(state.gates, gateId, (g) => {
        const patch = {};
        if (updatedGate && typeof updatedGate === 'object') {
          Object.assign(patch, updatedGate);
        }
        if (action.result && typeof action.result.status === 'string') patch.status = action.result.status;
        if (!patch.status) patch.status = 'resolved';
        return { ...g, ...patch };
      });
      return {
        ...state,
        gates: nextGates,
        pendingGateIds: nextPending,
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
