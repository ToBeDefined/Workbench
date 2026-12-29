import { selectFilteredTasks } from '../reducer.js';

export function taskDisplayId(task) {
  return String((task && (task.id ?? task.taskId)) ?? '');
}

export function buildTasksView(state) {
  const tasks = selectFilteredTasks(state);
  const statusFilter = (state.taskFilter && state.taskFilter.status) || 'all';
  const query = (state.taskFilter && state.taskFilter.query) || '';

  const statuses = [
    { id: 'all', label: '全部' },
    { id: 'running', label: '运行中' },
    { id: 'completed', label: '已完成' },
    { id: 'failed', label: '失败' },
  ];

  const cards = tasks.map((task) => {
    const id = taskDisplayId(task);
    return {
      tag: 'li',
      className: 'card task-item',
      attrs: { 'data-task-id': id },
      children: [
        { tag: 'h3', text: task.title || task.goal || id || '未命名任务' },
        { tag: 'p', className: 'muted', text: `状态: ${task.status || 'unknown'}` },
        ...(task.goal && task.title ? [{ tag: 'p', className: 'task-goal', text: task.goal }] : []),
        {
          tag: 'div',
          className: 'actions',
          children: [
            {
              tag: 'button',
              className: 'btn-secondary touch-target',
              text: '查看详情与证据',
              attrs: { type: 'button', 'data-action': 'open-task', 'data-task-id': id },
            },
          ],
        },
      ],
    };
  });

  return {
    tag: 'section',
    className: 'view-section tasks-section',
    attrs: { 'aria-label': '任务列表' },
    children: [
      {
        tag: 'div',
        className: 'tasks-toolbar',
        children: [
          {
            tag: 'div',
            className: 'filter-bar',
            children: statuses.map((s) => ({
              tag: 'button',
              className: `chip touch-target${statusFilter === s.id ? ' active' : ''}`,
              text: s.label,
              attrs: { type: 'button', 'data-action': 'filter-tasks-status', 'data-status': s.id },
            })),
          },
          {
            tag: 'input',
            className: 'text-input search-input',
            attrs: {
              type: 'search',
              placeholder: '搜索任务标题或目标',
              value: query,
              'data-role': 'task-search',
            },
          },
          {
            tag: 'button',
            className: 'btn-primary touch-target',
            text: '+ 新建任务',
            attrs: { type: 'button', 'data-action': 'switch-tab', 'data-tab': 'new-task' },
          },
        ],
      },
      {
        tag: 'ul',
        className: 'card-list',
        attrs: { id: 'tasks-list' },
        children: cards.length > 0
          ? cards
          : [{ tag: 'li', className: 'empty-state muted', text: state.tasksStatus === 'loading' ? '加载中…' : '暂无任务' }],
      },
    ],
  };
}
