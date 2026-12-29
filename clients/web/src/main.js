import { createInitialState, reducer } from './reducer.js';
import { createApiClient, extractFragmentToken, WEB_API_PATHS } from './api.js';
import { createSseClient } from './sse.js';
import { buildGatesView, isHighRiskGate } from './views/gates.js';
import { buildTasksView } from './views/tasks.js';
import { buildTaskDetailView } from './views/task-detail.js';
import { buildCreateTaskPayload, buildNewTaskView } from './views/new-task.js';

function mountVNode(doc, vnode) {
  if (!vnode) return doc.createTextNode('');
  if (vnode.tag === '#text') return doc.createTextNode(String(vnode.text ?? ''));

  const el = doc.createElement(vnode.tag || 'div');
  if (vnode.className) el.className = vnode.className;
  if (vnode.text !== undefined && vnode.text !== null) el.textContent = String(vnode.text);

  const attrs = vnode.attrs || {};
  for (const [key, value] of Object.entries(attrs)) {
    if (value === undefined || value === null || value === false) continue;
    if (key === 'value' && (vnode.tag === 'input' || vnode.tag === 'textarea' || vnode.tag === 'select')) {
      el.value = String(value);
      continue;
    }
    if (value === true) el.setAttribute(key, '');
    else el.setAttribute(key, String(value));
    if (key === 'disabled' && value === true) el.disabled = true;
  }
  if (attrs.disabled === true) el.disabled = true;

  for (const child of vnode.children || []) {
    el.appendChild(mountVNode(doc, child));
  }
  return el;
}

export function bootstrapApprovalApp(win, doc) {
  // Step 1 (before ANY network or async work): strip #t= token from address bar.
  const initialHash = win.location && typeof win.location.hash === 'string' ? win.location.hash : '';
  const fragmentToken = extractFragmentToken(initialHash);
  if (fragmentToken && win.history && typeof win.history.replaceState === 'function') {
    win.history.replaceState(null, '', (win.location.pathname || '/') + (win.location.search || ''));
  }

  let state = createInitialState();
  let csrfTokenInMemory = null;
  const gateNotes = {};
  let sseClient = null;

  const api = createApiClient({
    fetchImpl: (url, init) => win.fetch(url, init),
    getCsrfToken: () => csrfTokenInMemory || state.session.csrfToken || null,
  });

  const els = {
    conn: doc.getElementById('conn-status'),
    sse: doc.getElementById('sse-status'),
    banner: doc.getElementById('session-banner'),
    actionBanner: doc.getElementById('action-banner'),
    tabGates: doc.getElementById('tab-gates'),
    tabTasks: doc.getElementById('tab-tasks'),
    tabNewTask: doc.getElementById('tab-new-task'),
    viewRoot: doc.getElementById('view-root'),
  };

  function dispatch(action, options = {}) {
    state = reducer(state, action);
    if (!options.skipRender) render();
  }

  function render() {
    if (els.conn) {
      els.conn.textContent = state.session.status === 'ready'
        ? '已认证'
        : state.session.status === 'exchanging' ? '配对中' : '未认证';
    }
    if (els.sse) {
      const map = { connected: '实时：已连接', reconnecting: '实时：重连中', disconnected: '实时：未连接', error: '实时：错误' };
      els.sse.textContent = map[state.sse.status] || '实时：未连接';
      els.sse.setAttribute('data-state', state.sse.status);
    }
    if (els.banner) {
      let text = '正在加载…';
      if (state.session.status === 'exchanging') text = '正在验证一次性配对令牌…';
      else if (state.session.status === 'error') text = state.session.error || '配对链接无效或已过期，请重新生成配对链接';
      else if (state.session.status === 'unpaired') text = '请通过配对链接（含 #t= 一次性令牌）打开此页。';
      else text = '会话有效。审批与变更请求均带 CSRF 与幂等键。';
      els.banner.textContent = text;
    }
    if (els.actionBanner) {
      const msg = state.lastActionMessage;
      els.actionBanner.hidden = !msg;
      els.actionBanner.textContent = msg || '';
    }

    if (els.tabGates) els.tabGates.classList.toggle('active', state.activeTab === 'gates');
    if (els.tabTasks) els.tabTasks.classList.toggle('active', state.activeTab === 'tasks' || state.activeTab === 'task-detail');
    if (els.tabNewTask) els.tabNewTask.classList.toggle('active', state.activeTab === 'new-task');

    if (els.viewRoot) {
      let vnode = buildGatesView(state, { gateNotes });
      if (state.activeTab === 'tasks') vnode = buildTasksView(state);
      else if (state.activeTab === 'task-detail') vnode = buildTaskDetailView(state);
      else if (state.activeTab === 'new-task') vnode = buildNewTaskView(state);
      els.viewRoot.replaceChildren(mountVNode(doc, vnode));
    }
  }

  async function refreshGates() {
    dispatch({ type: 'gates/load_start' });
    try {
      const data = await api.listGates();
      dispatch({ type: 'gates/load_ok', gates: data });
      if (state.session.status !== 'ready') {
        dispatch({ type: 'session/ready_from_cookie' });
        startSseIfNeeded();
      }
    } catch (err) {
      dispatch({ type: 'gates/load_error', error: err && err.message ? err.message : '加载失败' });
      if (err && (err.status === 401 || err.status === 403) && state.session.status !== 'error') {
        dispatch({ type: 'session/exchange_error', error: '会话未认证或已过期，请使用配对链接（含 #t=）重新打开' });
      }
    }
  }

  async function refreshTasks() {
    dispatch({ type: 'tasks/load_start' });
    try {
      const data = await api.listTasks();
      dispatch({ type: 'tasks/load_ok', tasks: data });
    } catch (err) {
      dispatch({ type: 'tasks/load_error', error: err && err.message ? err.message : '加载任务失败' });
    }
  }

  async function openTaskDetail(taskId) {
    if (!taskId) return;
    dispatch({ type: 'task/select', taskId });
    await loadTaskDetail(taskId);
  }

  async function loadTaskDetail(taskId) {
    dispatch({ type: 'task/detail_start' });
    try {
      const [listData, evidenceData] = await Promise.all([
        api.listTasks(),
        api.getTaskEvidence(taskId),
      ]);
      const allTasks = Array.isArray(listData) ? listData : (listData && Array.isArray(listData.tasks) ? listData.tasks : []);
      dispatch({ type: 'tasks/load_ok', tasks: allTasks });
      const task = allTasks.find((t) => String(t && (t.id ?? t.taskId)) === String(taskId)) || { id: taskId };
      const evidence = Array.isArray(evidenceData)
        ? evidenceData
        : evidenceData && Array.isArray(evidenceData.evidence)
          ? evidenceData.evidence
          : evidenceData && Array.isArray(evidenceData.items)
            ? evidenceData.items
            : [];
      dispatch({ type: 'task/detail_ok', task, evidence });
    } catch (err) {
      dispatch({ type: 'task/detail_error', error: err && err.message ? err.message : '加载详情失败' });
    }
  }

  async function submitResolve(gateId, choice, note) {
    const gate = state.gates.find((g) => String(g && (g.id ?? g.gateId)) === String(gateId));
    if (isHighRiskGate(gate) && choice !== 'reject' && String(note || '').trim() === '') {
      dispatch({ type: 'gate/resolve_error', gateId, error: '高风险审批必须填写备注后确认提交' });
      return;
    }
    const expectedRevision = gate && typeof gate.revision === 'number' ? gate.revision : undefined;
    dispatch({ type: 'gate/resolve_start', gateId });
    try {
      const body = { choice };
      if (typeof note === 'string' && note.trim() !== '') body.note = note.trim();
      if (typeof expectedRevision === 'number') body.expectedRevision = expectedRevision;
      const res = await api.resolveGate(gateId, body);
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

  async function submitNewTask() {
    if (state.submittingTask) return;
    let payload;
    try {
      payload = buildCreateTaskPayload(state.newTaskDraft);
    } catch (err) {
      dispatch({ type: 'task/create_error', error: err && err.message ? err.message : '参数无效' });
      return;
    }
    dispatch({ type: 'task/create_start' });
    try {
      const res = await api.createTask(payload);
      dispatch({ type: 'task/create_ok', task: (res && (res.task || res)) || null });
      await refreshTasks();
    } catch (err) {
      dispatch({ type: 'task/create_error', error: err && err.message ? err.message : '提交任务失败' });
    }
  }

  function startSseIfNeeded() {
    if (sseClient || state.session.status !== 'ready') return;
    const ES = win.EventSource || (typeof EventSource !== 'undefined' ? EventSource : undefined);
    sseClient = createSseClient({
      url: WEB_API_PATHS.events,
      EventSourceImpl: ES,
      onStatus: (s) => dispatch({ type: 'sse/status', status: s.status, error: s.error }),
      onEvent: (ev) => {
        dispatch({ type: 'sse/event', ...ev });
      },
    });
    sseClient.start();
  }

  function onClick(ev) {
    const target = ev.target && typeof ev.target.closest === 'function' ? ev.target.closest('[data-action]') : null;
    if (!target) return;
    const action = target.getAttribute('data-action');
    const gateId = target.getAttribute('data-gate-id');
    if (action === 'switch-tab') {
      const tab = target.getAttribute('data-tab') || 'gates';
      dispatch({ type: 'tab/set', tab });
      if (tab === 'gates') void refreshGates();
      if (tab === 'tasks') void refreshTasks();
    } else if (action === 'filter-gates') {
      dispatch({ type: 'gates/filter', filter: target.getAttribute('data-filter') || 'all' });
    } else if (action === 'filter-tasks-status') {
      dispatch({ type: 'tasks/filter', status: target.getAttribute('data-status') || 'all' });
    } else if (action === 'approve-gate' && gateId) {
      void submitResolve(gateId, 'approve');
    } else if (action === 'reject-gate' && gateId) {
      void submitResolve(gateId, 'reject');
    } else if (action === 'confirm-approve-gate' && gateId) {
      void submitResolve(gateId, 'approve', gateNotes[gateId] || '');
    } else if (action === 'open-task') {
      void openTaskDetail(target.getAttribute('data-task-id'));
    } else if (action === 'back-to-tasks') {
      dispatch({ type: 'tab/set', tab: 'tasks' });
      void refreshTasks();
    } else if (action === 'refresh-task-detail') {
      void loadTaskDetail(target.getAttribute('data-task-id') || state.selectedTaskId);
    }
  }

  function onInput(ev) {
    const target = ev.target;
    if (!target || !target.getAttribute) return;
    const role = target.getAttribute('data-role');
    if (role === 'gate-note') {
      const id = target.getAttribute('data-gate-id');
      gateNotes[id] = String(target.value || '');
      const section = typeof target.closest === 'function' ? target.closest('[data-role="high-risk-confirm"]') : null;
      const btn = section && typeof section.querySelector === 'function'
        ? section.querySelector('[data-role="confirm-gate-btn"]')
        : null;
      if (btn) btn.disabled = gateNotes[id].trim().length === 0 || Boolean(state.pendingGateIds[id]);
      return;
    }
    if (role === 'task-search') {
      dispatch({ type: 'tasks/filter', query: String(target.value || '') });
      const inputAfter = els.viewRoot && typeof els.viewRoot.querySelector === 'function'
        ? els.viewRoot.querySelector('[data-role="task-search"]')
        : null;
      if (inputAfter && typeof inputAfter.focus === 'function') {
        inputAfter.focus();
        if (typeof inputAfter.setSelectionRange === 'function') {
          const len = inputAfter.value.length;
          inputAfter.setSelectionRange(len, len);
        }
      }
      return;
    }
    const field = target.getAttribute('data-field');
    if (field) {
      dispatch({ type: 'new_task/update', field, value: String(target.value || '') }, { skipRender: true });
      const form = els.viewRoot && typeof els.viewRoot.querySelector === 'function'
        ? els.viewRoot.querySelector('[data-role="new-task-form"]')
        : null;
      const submitBtn = form && typeof form.querySelector === 'function'
        ? form.querySelector('[data-action="submit-new-task"]')
        : null;
      if (submitBtn) submitBtn.disabled = String(state.newTaskDraft.goal || '').trim().length === 0;
    }
  }

  function onSubmit(ev) {
    const form = ev.target;
    if (form && typeof form.getAttribute === 'function' && form.getAttribute('data-role') === 'new-task-form') {
      ev.preventDefault();
      void submitNewTask();
    }
  }

  doc.addEventListener('click', onClick);
  doc.addEventListener('input', onInput);
  doc.addEventListener('submit', onSubmit);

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
          accountId: res && res.accountId,
          scopes: res && res.scopes,
        });
      } catch (err) {
        const msg = err && (err.status === 401 || err.status === 410 || err.status === 400)
          ? '配对链接无效或已过期，请重新生成配对链接'
          : `配对请求失败：${err && err.message ? err.message : '网络错误'}`;
        dispatch({ type: 'session/exchange_error', error: msg });
        return;
      }
    }
    await refreshGates();
    await refreshTasks();
    startSseIfNeeded();
  }

  void start();
  return {
    getState: () => state,
    refreshGates,
    refreshTasks,
    submitResolve,
    submitNewTask,
    openTaskDetail,
    dispose() {
      if (sseClient) sseClient.close();
      sseClient = null;
      doc.removeEventListener('click', onClick);
      doc.removeEventListener('input', onInput);
      doc.removeEventListener('submit', onSubmit);
    },
  };
}

if (typeof window !== 'undefined' && typeof document !== 'undefined') {
  bootstrapApprovalApp(window, document);
}
