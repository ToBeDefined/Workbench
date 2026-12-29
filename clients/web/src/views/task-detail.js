export function isSafeEvidenceImageSrc(src) {
  if (typeof src !== 'string' || src.length === 0) return false;
  if (src.startsWith('data:image/') || src.startsWith('blob:')) return true;
  return src.startsWith('/') && !src.startsWith('//') && !src.includes('\\');
}

function buildEvidenceNode(item, index) {
  if (!item || typeof item !== 'object') {
    return { tag: 'li', className: 'card evidence-item', text: String(item ?? '') };
  }
  const kind = String(item.kind ?? item.type ?? 'log');
  const title = item.title || item.name || `${kind} #${index + 1}`;
  const rawSrc = item.imageUrl || item.thumbnailUrl || item.dataUrl || item.url || item.href || '';
  const children = [{ tag: 'h4', text: title }];

  if ((kind === 'screenshot' || kind === 'image' || item.imageUrl || item.dataUrl) && isSafeEvidenceImageSrc(rawSrc)) {
    children.push({
      tag: 'img',
      className: 'evidence-image',
      attrs: { src: rawSrc, alt: title, loading: 'lazy' },
    });
  }
  if (item.summary || item.text || item.log) {
    children.push({ tag: 'pre', className: 'evidence-text', text: String(item.summary || item.text || item.log).slice(0, 4000) });
  }
  if (isSafeEvidenceImageSrc(rawSrc) && !item.dataUrl) {
    children.push({
      tag: 'a',
      className: 'evidence-link touch-target',
      text: '打开原始证据',
      attrs: { href: rawSrc, target: '_blank', rel: 'noopener noreferrer' },
    });
  }
  return { tag: 'li', className: 'card evidence-item', children };
}

export function buildTaskDetailView(state) {
  const detail = state.taskDetail || { status: 'idle', task: null, evidence: [] };
  const task = detail.task;
  const children = [
    {
      tag: 'div',
      className: 'detail-toolbar',
      children: [
        {
          tag: 'button',
          className: 'btn-secondary touch-target',
          text: '← 返回任务列表',
          attrs: { type: 'button', 'data-action': 'back-to-tasks' },
        },
        {
          tag: 'button',
          className: 'btn-secondary touch-target',
          text: '刷新证据',
          attrs: { type: 'button', 'data-action': 'refresh-task-detail', 'data-task-id': state.selectedTaskId || '' },
        },
      ],
    },
  ];

  if (detail.status === 'loading') {
    children.push({ tag: 'p', className: 'muted', text: '正在加载任务详情…' });
    return { tag: 'section', className: 'view-section task-detail-section', children };
  }
  if (detail.status === 'error') {
    children.push({ tag: 'p', className: 'error-text', text: detail.error || '加载任务详情失败' });
    return { tag: 'section', className: 'view-section task-detail-section', children };
  }

  if (task) {
    children.push({
      tag: 'article',
      className: 'card task-detail-card',
      children: [
        { tag: 'h2', text: task.title || task.goal || task.id || state.selectedTaskId || '任务详情' },
        { tag: 'p', className: 'muted', text: `ID: ${task.id ?? state.selectedTaskId ?? '-'} · 状态: ${task.status || 'unknown'}` },
        ...(task.goal ? [{ tag: 'p', className: 'task-goal', text: task.goal }] : []),
      ],
    });
  }

  const evidence = Array.isArray(detail.evidence) ? detail.evidence : [];
  children.push({
    tag: 'h3',
    className: 'section-subtitle',
    text: `验证证据（${evidence.length}）`,
  });
  children.push({
    tag: 'ul',
    className: 'card-list evidence-list',
    children: evidence.length > 0
      ? evidence.map((item, idx) => buildEvidenceNode(item, idx))
      : [{ tag: 'li', className: 'empty-state muted', text: '暂无验证证据截图或日志' }],
  });

  return { tag: 'section', className: 'view-section task-detail-section', children };
}
