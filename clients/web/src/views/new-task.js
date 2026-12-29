export function buildCreateTaskPayload(draft = {}) {
  const goal = String(draft.goal ?? '').trim();
  if (!goal) throw new Error('任务目标（goal）不能为空');
  const body = { goal };
  const projectRef = String(draft.projectRef ?? '').trim();
  if (projectRef) {
    body.cwdRef = projectRef;
  }
  if (draft.maxCostUsd !== '' && draft.maxCostUsd !== undefined && draft.maxCostUsd !== null) {
    const maxCostUsd = Number(draft.maxCostUsd);
    if (Number.isFinite(maxCostUsd) && maxCostUsd > 0) body.maxCostUsd = maxCostUsd;
  }
  if (draft.maxTurns !== '' && draft.maxTurns !== undefined && draft.maxTurns !== null) {
    const maxTurns = Number(draft.maxTurns);
    if (Number.isInteger(maxTurns) && maxTurns > 0) body.maxTurns = maxTurns;
  }
  return body;
}

export function buildNewTaskView(state) {
  const draft = state.newTaskDraft || { goal: '', projectRef: '', maxCostUsd: '', maxTurns: '' };
  const canSubmit = !state.submittingTask && String(draft.goal || '').trim().length > 0;

  return {
    tag: 'section',
    className: 'view-section new-task-section',
    attrs: { 'aria-label': '新建任务' },
    children: [
      {
        tag: 'form',
        className: 'card new-task-form',
        attrs: { id: 'new-task-form', 'data-role': 'new-task-form', novalidate: true },
        children: [
          { tag: 'h2', text: '新建远程任务' },
          { tag: 'p', className: 'muted', text: '任务将在已授权的项目引用与预算上限内执行；所有副作用受服务端策略与审批门约束。' },
          {
            tag: 'label',
            className: 'field-label',
            children: [
              { tag: 'span', text: '任务目标（必填）' },
              {
                tag: 'textarea',
                className: 'text-area',
                attrs: {
                  name: 'goal',
                  value: draft.goal || '',
                  rows: 4,
                  placeholder: '描述需要分析、设计、实现与验证的目标',
                  'data-field': 'goal',
                },
              },
            ],
          },
          {
            tag: 'label',
            className: 'field-label',
            children: [
              { tag: 'span', text: '项目引用 Key（服务端预登记 allowedProjectRefs，可留空用默认）' },
              {
                tag: 'input',
                className: 'text-input',
                attrs: {
                  type: 'text',
                  name: 'projectRef',
                  value: draft.projectRef || '',
                  placeholder: '例如 default-project',
                  'data-field': 'projectRef',
                },
              },
            ],
          },
          {
            tag: 'div',
            className: 'form-grid-2',
            children: [
              {
                tag: 'label',
                className: 'field-label',
                children: [
                  { tag: 'span', text: '预算上限 USD（可选）' },
                  {
                    tag: 'input',
                    className: 'text-input',
                    attrs: {
                      type: 'number',
                      min: '0',
                      step: '0.5',
                      name: 'maxCostUsd',
                      value: draft.maxCostUsd || '',
                      'data-field': 'maxCostUsd',
                    },
                  },
                ],
              },
              {
                tag: 'label',
                className: 'field-label',
                children: [
                  { tag: 'span', text: '最大轮次（可选）' },
                  {
                    tag: 'input',
                    className: 'text-input',
                    attrs: {
                      type: 'number',
                      min: '1',
                      step: '1',
                      name: 'maxTurns',
                      value: draft.maxTurns || '',
                      'data-field': 'maxTurns',
                    },
                  },
                ],
              },
            ],
          },
          ...(state.newTaskError ? [{ tag: 'p', className: 'error-text', text: state.newTaskError }] : []),
          {
            tag: 'div',
            className: 'actions',
            children: [
              {
                tag: 'button',
                className: 'btn-primary touch-target',
                text: state.submittingTask ? '提交中…' : '提交任务',
                attrs: { type: 'submit', 'data-action': 'submit-new-task', disabled: canSubmit ? undefined : true },
              },
            ],
          },
        ],
      },
    ],
  };
}
