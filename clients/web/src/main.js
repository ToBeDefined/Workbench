import { createInitialState, reducer } from './reducer.js';
import { createApiClient, extractFragmentToken } from './api.js';

const HIGH_RISK_VALUES = new Set(['A4', 'high']);

function makeEl(doc, tag, className, text) {
  const el = doc.createElement(tag);
  if (className) el.className = className;
  if (text !== undefined && text !== null) el.textContent = String(text);
  return el;
}

export function bootstrapApprovalApp(win, doc) {
  // Step 1 (before ANY fetch): read #t= token and strip it from the address bar immediately.
  const initialHash = win.location && typeof win.location.hash === 'string' ? win.location.hash : '';
  const fragmentToken = extractFragmentToken(initialHash);
  if (fragmentToken && win.history && typeof win.history.replaceState === 'function') {
    win.history.replaceState(null, '', win.location.pathname + (win.location.search || ''));
  }

  let state = createInitialState();
  let csrfTokenInMemory = null;

  const api = createApiClient({
    fetchImpl: (url, init) => win.fetch(url, init),
    getCsrfToken: () => csrfTokenInMemory || state.session.csrfToken || null,
  });

  const els = {
    conn: doc.getElementById('conn-status'),
    banner: doc.getElementById('session-banner'),
    tabGates: doc.getElementById('tab-gates'),
    tabTasks: doc.getElementById('tab-tasks'),
    gatesView: doc.getElementById('gates-view'),
    tasksView: doc.getElementById('tasks-view'),
    gatesList: doc.getElementById('gates-list'),
    tasksList: doc.getElementById('tasks-list'),
  };

  function dispatch(action) {
    state = reducer(state, action);
    render();
  }

  function render() {
    if (els.conn) {
      els.conn.textContent =
        state.session.status === 'ready' ? '已认证' : state.session.status === 'exchanging' ? '配对中' : '未认证';
    }
    if (els.banner) {
      let text = '正在加载…';
      if (state.session.status === 'exchanging') text = '正在验证一次性配对令牌…';
      else if (state.session.status === 'error') text = state.session.error || '配对链接无效或已过期，请重新获取审批链接。';
      else if (state.session.status === 'unpaired') text = '请通过本机审批链接（含 #t= 一次性令牌）打开此页。';
      else if (state.lastActionMessage) text = state.lastActionMessage;
      else if (state.session.status === 'ready') text = '会话有效。审批操作均使用一次性幂等键与 CSRF 校验。';
      els.banner.textContent = text;
    }

    if (els.tabGates) els.tabGates.classList.toggle('active', state.activeTab === 'gates');
    if (els.tabTasks) els.tabTasks.classList.toggle('active', state.activeTab === 'tasks');
    if (els.gatesView) els.gatesView.hidden = state.activeTab !== 'gates';
    if (els.tasksView) els.tasksView.hidden = state.activeTab !== 'tasks';

    renderGates();
    renderTasks();
  }

  function renderGates() {
    if (!els.gatesList) return;
    const nodes = [];
    for (const gate of state.gates) {
      const gateId = String(gate.id ?? gate.gateId ?? '');
      const li = makeEl(doc, 'li', 'gate-item');
      li.setAttribute('data-gate-id', gateId);

      li.appendChild(makeEl(doc, 'h3', '', gate.title || gate.summary || gateId));
      if (gate.summary && gate.title) li.appendChild(makeEl(doc, 'p', 'muted', gate.summary));

      const meta = makeEl(doc, 'div', 'gate-meta', `状态: ${gate.status || 'unknown'} · 风险: ${gate.riskClass || 'n/a'}`);
      li.appendChild(meta);

      const isOpen = String(gate.status || 'open') === 'open';
      const pending = Boolean(state.pendingGateIds[gateId]);
      if (isOpen) {
        const actions = makeEl(doc, 'div', 'actions');
        const approveBtn = makeEl(doc, 'button', 'btn-approve touch-target', pending ? '提交中…' : '批准');
        approveBtn.type = 'button';
        approveBtn.disabled = pending;
        approveBtn.addEventListener('click', () => {
          if (HIGH_RISK_VALUES.has(String(gate.riskClass || ''))) {
            if (typeof win.confirm === 'function' && !win.confirm('这是高风险审批操作，确认批准吗？')) return;
          }
          void submitResolve(gateId, 'approve');
        });
        actions.appendChild(approveBtn);

        const rejectBtn = makeEl(doc, 'button', 'btn-reject touch-target', '拒绝');
        rejectBtn.type = 'button';
        rejectBtn.disabled = pending;
        rejectBtn.addEventListener('click', () => {
          void submitResolve(gateId, 'reject');
        });
        actions.appendChild(rejectBtn);
        li.appendChild(actions);
      }
      nodes.push(li);
    }
    if (nodes.length === 0) nodes.push(makeEl(doc, 'li', 'muted', state.gatesStatus === 'loading' ? '加载中…' : '当前没有审批门'));
    els.gatesList.replaceChildren(...nodes);
  }

  function renderTasks() {
    if (!els.tasksList) return;
    const nodes = [];
    for (const task of state.tasks) {
      const li = makeEl(doc, 'li', 'task-item');
      li.appendChild(makeEl(doc, 'h3', '', task.title || task.goal || task.id || '未命名任务'));
      li.appendChild(makeEl(doc, 'p', 'muted', `状态: ${task.status || 'unknown'}`));
      nodes.push(li);
    }
    if (nodes.length === 0) nodes.push(makeEl(doc, 'li', 'muted', state.tasksStatus === 'loading' ? '加载中…' : '暂无任务'));
    els.tasksList.replaceChildren(...nodes);
  }

  async function refreshGates() {
    dispatch({ type: 'gates/load_start' });
    try {
      const data = await api.listGates();
      dispatch({ type: 'gates/load_ok', gates: data });
      if (state.session.status !== 'ready') dispatch({ type: 'session/ready_from_cookie' });
    } catch (err) {
      dispatch({ type: 'gates/load_error', error: err && err.message ? err.message : '加载失败' });
      if (err && err.status === 401 && state.session.status !== 'error') {
        dispatch({ type: 'session/exchange_error', error: '会话未认证或已过期，请使用审批链接（含 #t=）打开' });
      }
    }
  }

  async function refreshTasks() {
    dispatch({ type: 'tasks/load_start' });
    try {
      const data = await api.listTasks();
      dispatch({ type: 'tasks/load_ok', tasks: data });
    } catch {
      dispatch({ type: 'tasks/load_error' });
    }
  }

  async function submitResolve(gateId, choice) {
    dispatch({ type: 'gate/resolve_start', gateId });
    try {
      const res = await api.resolveGate(gateId, choice);
      dispatch({ type: 'gate/resolve_ok', gateId, result: res });
      await refreshGates();
    } catch (err) {
      if (err && err.status === 409) {
        dispatch({ type: 'gate/resolve_conflict', gateId, message: '该审批已被其他端处理，已刷新最新状态' });
        await refreshGates();
      } else {
        dispatch({ type: 'gate/resolve_error', gateId, error: err && err.message ? err.message : '审批失败' });
      }
    }
  }

  if (els.tabGates) els.tabGates.addEventListener('click', () => dispatch({ type: 'tab/set', tab: 'gates' }));
  if (els.tabTasks) els.tabTasks.addEventListener('click', () => {
    dispatch({ type: 'tab/set', tab: 'tasks' });
    void refreshTasks();
  });

  async function start() {
    render();
    if (fragmentToken) {
      dispatch({ type: 'session/exchange_start' });
      try {
        const res = await api.exchange(fragmentToken);
        csrfTokenInMemory = res && res.csrfToken ? res.csrfToken : null;
        dispatch({
          type: 'session/exchange_ok',
          csrfToken: csrfTokenInMemory,
          principalId: res && res.principalId,
          scopes: res && res.scopes,
        });
      } catch (err) {
        const msg = err && (err.status === 401 || err.status === 410 || err.status === 400)
          ? '配对链接无效或已过期，请重新生成审批链接。'
          : `配对请求失败：${err && err.message ? err.message : '网络错误'}`;
        dispatch({ type: 'session/exchange_error', error: msg });
        return;
      }
    }
    await refreshGates();
    await refreshTasks();
  }

  void start();
  return { getState: () => state, refreshGates, submitResolve };
}

if (typeof window !== 'undefined' && typeof document !== 'undefined') {
  bootstrapApprovalApp(window, document);
}
