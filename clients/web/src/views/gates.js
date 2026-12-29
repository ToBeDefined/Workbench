import { selectFilteredGates } from '../reducer.js';

export function gateRiskLevel(gate) {
  const raw = gate && (gate.riskLevel ?? gate.riskClass);
  return String(raw ?? 'low').toLowerCase();
}

export function isHighRiskGate(gate) {
  const level = gateRiskLevel(gate);
  return level === 'high' || level === 'a4';
}

export function gateDisplayId(gate) {
  return String((gate && (gate.id ?? gate.gateId)) ?? '');
}

export function buildGatesView(state, uiState = {}) {
  const filter = state.gateFilter || 'all';
  const gates = selectFilteredGates(state);
  const notes = uiState.gateNotes || {};

  const filterButtons = [
    { id: 'all', label: '全部' },
    { id: 'open', label: '待审批' },
    { id: 'resolved', label: '已处理' },
    { id: 'high', label: '高风险' },
  ].map((item) => ({
    tag: 'button',
    className: `chip touch-target${filter === item.id ? ' active' : ''}`,
    text: item.label,
    attrs: { type: 'button', 'data-action': 'filter-gates', 'data-filter': item.id },
  }));

  const cards = gates.map((gate) => {
    const id = gateDisplayId(gate);
    const status = String(gate.status || 'open');
    const isOpen = status === 'open' || status === 'pending';
    const pending = Boolean(state.pendingGateIds[id]);
    const high = isHighRiskGate(gate);
    const note = typeof notes[id] === 'string' ? notes[id] : (typeof gate.draftNote === 'string' ? gate.draftNote : '');
    const conflict = Boolean(state.conflictGateIds && state.conflictGateIds[id]);

    const children = [
      { tag: 'h3', text: gate.title || gate.summary || id },
      { tag: 'p', className: 'muted gate-meta', text: `状态: ${status} · 风险: ${high ? 'high' : gateRiskLevel(gate)}` },
    ];
    if (gate.summary && gate.title) children.splice(1, 0, { tag: 'p', className: 'gate-summary', text: gate.summary });
    if (conflict) {
      children.push({ tag: 'p', className: 'conflict-note', text: '该审批已被其他端处理，正在刷新状态' });
    }

    if (isOpen) {
      if (high) {
        children.push({
          tag: 'div',
          className: 'high-risk-confirm',
          attrs: { 'data-role': 'high-risk-confirm', 'data-gate-id': id },
          children: [
            { tag: 'p', className: 'risk-warning', text: '高风险操作：请填写审批备注并二次确认后才执行' },
            {
              tag: 'input',
              className: 'text-input',
              attrs: {
                type: 'text',
                'data-role': 'gate-note',
                'data-gate-id': id,
                placeholder: '审批备注（必填）',
                value: note,
              },
            },
            {
              tag: 'div',
              className: 'actions',
              children: [
                {
                  tag: 'button',
                  className: 'btn-approve touch-target',
                  text: pending ? '提交中…' : '确认批准（高风险）',
                  attrs: {
                    type: 'button',
                    'data-action': 'confirm-approve-gate',
                    'data-role': 'confirm-gate-btn',
                    'data-gate-id': id,
                    disabled: pending || note.trim().length === 0,
                  },
                },
                {
                  tag: 'button',
                  className: 'btn-reject touch-target',
                  text: pending ? '提交中…' : '拒绝',
                  attrs: { type: 'button', 'data-action': 'reject-gate', 'data-gate-id': id, disabled: pending },
                },
              ],
            },
          ],
        });
      } else {
        children.push({
          tag: 'div',
          className: 'actions',
          children: [
            {
              tag: 'button',
              className: 'btn-approve touch-target',
              text: pending ? '提交中…' : '批准',
              attrs: { type: 'button', 'data-action': 'approve-gate', 'data-gate-id': id, disabled: pending },
            },
            {
              tag: 'button',
              className: 'btn-reject touch-target',
              text: pending ? '提交中…' : '拒绝',
              attrs: { type: 'button', 'data-action': 'reject-gate', 'data-gate-id': id, disabled: pending },
            },
          ],
        });
      }
    }

    return {
      tag: 'li',
      className: `card gate-item${high ? ' high-risk' : ''}`,
      attrs: { 'data-gate-id': id, 'data-risk': high ? 'high' : gateRiskLevel(gate) },
      children,
    };
  });

  const listChildren = cards.length > 0
    ? cards
    : [{ tag: 'li', className: 'empty-state muted', text: state.gatesStatus === 'loading' ? '加载中…' : '当前筛选条件下没有审批门' }];

  return {
    tag: 'section',
    className: 'view-section gates-section',
    attrs: { 'aria-label': '审批门收件箱' },
    children: [
      { tag: 'div', className: 'filter-bar', children: filterButtons },
      { tag: 'ul', className: 'card-list', attrs: { id: 'gates-list' }, children: listChildren },
    ],
  };
}
