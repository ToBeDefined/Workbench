// Additional mockups: TSP cockpit, Remote Web (mobile+desktop synced), omp native TSP, and MockHost.
(function (root) {
  const M = () => root.WORKSTATION_MK;

  // =====================================================================
  // Mockup 3: TSP Full-screen Workflow Cockpit (TS speaking TSP)
  // =====================================================================
  const COCK_NODES = [
    { id: 'cn1', name: '需求契约', st: 'done', dur: '48s', th: 'a91f4c2', cost: '$0.21', attempts: 1, io: '输入：一句话任务\n输出：TaskSpec + 4 条验收标准 + protectedPaths', note: '验收契约 v1 已冻结，protectedPaths = Tests/FeedAcceptanceTests.swift' },
    { id: 'cn2', name: 'Plan DAG', st: 'done', dur: '31s', th: 'a91f4c2', cost: '$0.14', attempts: 1, io: '输入：验收契约 + 仓库索引\n输出：5 节点 Plan DAG', note: 'WorkUnit 拆分完成，UI 与数据层 WorkUnit 文件不相交可并行' },
    { id: 'cn3', name: 'Writer 实现', st: 'done', dur: '6m 12s', th: 'e6b2d91', cost: '$1.42', attempts: 2, io: '输入：Capsule v2（treeHash a91f4c2）\n输出：代码提交 + 本地单测通过', note: '第 1 次实现单测少 2 条断言失败，本地自修一次后通过，产生新 treeHash e6b2d91' },
    { id: 'cn4', name: '双端模拟器验证', st: 'run', dur: '2m 40s', th: 'e6b2d91', cost: '$1.18', attempts: 2, io: '输入：buildArtifactSha + 2 个模拟器租约\n输出：VerificationEvidence (CAS)', note: 'iOS Workstation-iPhone-16 已 pass；Android workstation_pixel_8 正在重跑下拉刷新手势断言' },
    { id: 'cn5', name: 'Draft MR 创建', st: 'wait', dur: '—', th: 'e6b2d91', cost: '$0.00', attempts: 0, io: '输入：验证证据包\n输出：Draft MR !482 + 验证报告', note: '等待验证门禁全过后执行；先查 open MR 保证幂等' },
    { id: 'cn6', name: 'CI 绿跟踪', st: 'wait', dur: '—', th: '—', cost: '$0.00', attempts: 0, io: '输入：MR headSha\n输出：ready_to_merge_report（停止）', note: '进入 waiting_ci 后挂起，不占用模型 turn，绝不自动 merge' },
  ];

  globalThis.WORKSTATION_MOCKUPS.push({
    id: 'tsp-cockpit',
    title: 'TSP 全屏工作流驾驶舱（官方 @stencil-hq/tern TSX 渲染）',
    shortTitle: 'TSP 工作流驾驶舱',
    group: 'mock',
    badge: 'TSX TSP 设计稿（R2）',
    lead: '用 Tern 官方 TypeScript TSP SDK（@stencil-hq/tern 1.0.6，已实测 npm latest、零运行时依赖）编写 TSX 组件树，在 pane 中以 mode:"screen", font:"sans" 运行：所有卡片、stats、tabs、表格与 trace 都由 Tern 的 tern-surface 原生渲染，SDK 自动处理 key diff 与流式 append。可通过 ws pane open 或插件 Luau open-cockpit 拉起，天然支持 Tern remote 远程 pane。',
    badges: ['官方 @stencil-hq/tern TSX', 'TSX 编写 · 零 Rust 代码', '原生组件 diff 不闪屏'],
    nativeWidth: 1280,
    nativeHeight: 800,
    notes: [
      ['落地代码', 'packages/tsp-panes/src/{runtime.ts,mission-pane.tsx}（任务 M2-TSP-01 / M2-TSP-02 / M2-TSP-03），package.json 固定依赖 @stencil-hq/tern 1.0.6，tsconfig jsxImportSource 指向它'],
      ['与 Luau ui.luau 的区别', 'Luau 插件适合侧栏/状态栏伴随小组件与 cx.git:annotate 批注；TSX TSP 面板跑独立 Node 进程，无 ui.luau 32 模块/1MiB/禁网限制，可直接连 Core UDS，重型主面板用它'],
      ['TSP 特性体现', '下方 key legend、Program Status（OSC 7501 控制关闭确认）、历史节点文档原地更新、over ssh / tern remote 透传'],
      ['交互试试', '点击上方阶段卡片查看右侧详情；点「模拟推进一步」看节点状态与统计原地流转；切换三个 Tab 与表格行'],
    ],
    createState(params = {}) {
      return { tab: params.tab || 'topo', selNode: params.node ? Number(params.node) : 3, selRow: 0, stepOffset: 0, paused: false };
    },
    renderToolbar(state) {
      const W = M();
      return `<span class="lbl">模拟运行</span>${W.btn(state.paused ? '继续运行' : '暂停运行', 'ck-pause', { variant: 'quiet' })}${W.btn('模拟推进一步', 'ck-step', { variant: 'primary' })}<span class="lbl" style="margin-left:8px">说明：在真实 TSP 中，程序只在节点状态变化时发送 diff ops（如 ["replace","cn4",...]），不整屏重绘。</span>`;
    },
    action(state, act, ds) {
      if (act === 'ck-tab') {
        state.tab = ds.id;
        return true;
      }
      if (act === 'ck-sel-node') {
        state.selNode = Number(ds.idx);
        return true;
      }
      if (act === 'ck-sel-row') {
        state.selRow = Number(ds.idx);
        return true;
      }
      if (act === 'ck-pause') {
        state.paused = !state.paused;
        return true;
      }
      if (act === 'ck-step') {
        if (!state.paused) state.stepOffset++;
        return true;
      }
      return false;
    },
    render(state) {
      const W = M();
      const shift = state.stepOffset;
      const effStatus = (i, base) => {
        if (base === 'done') return 'done';
        if (base === 'run') {
          const adv = i + shift;
          if (adv >= 6) return 'done';
          return 'run';
        }
        if (base === 'wait') {
          if (i + shift <= 4) return 'wait';
          if (i + shift === 5 || i + shift === 6) return 'run';
          return 'done';
        }
        return base;
      };
      const statuses = COCK_NODES.map((n, i) => effStatus(i, n.st));
      const activeLabel = statuses.includes('run') ? COCK_NODES[statuses.indexOf('run')].name : '全部完成（待人工 Merge）';
      const statsHtml = W.stats([
        { label: '当前活跃阶段', value: state.paused ? '已暂停' : activeLabel, sub: state.paused ? '用户按 p 挂起' : 'Program Status: working' },
        { label: '已完成阶段', value: `${statuses.filter((s) => s === 'done').length} / 6`, sub: 'DAG 拓扑序推进' },
        { label: '代码 treeHash', value: 'e6b2d91', sub: '证据与代码一致' },
        { label: '已花预算', value: shift > 2 ? '$3.68' : '$2.95', sub: '硬上限 $20.00' },
      ]);

      const tabBar = W.tabs([
        { id: 'topo', label: '运行拓扑' },
        { id: 'units', label: '工作单元', count: 5 },
        { id: 'events', label: '事件流' },
      ], state.tab, 'ck-tab');

      let body = '';
      if (state.tab === 'topo') {
        const nodesHtml = COCK_NODES.map((n, i) => {
          const st = statuses[i];
          const tone = st === 'done' ? 'var(--ok)' : st === 'run' ? 'var(--accent)' : 'var(--t4)';
          const txt = st === 'done' ? '已完成' : st === 'run' ? '运行中…' : '等待依赖';
          return `<button type="button" class="mk-node-chip${state.selNode === i ? ' sel' : ''}" data-act="ck-sel-node" data-idx="${i}">
            <span style="display:flex;align-items:center;gap:6px"><span class="mk-dot" style="background:${tone}"></span><span class="mk-node-chip-n">${W.esc(n.name)}</span></span>
            <span class="mk-node-chip-s">${txt} · ${n.dur}</span>
          </button>`;
        }).join('<div style="display:flex;align-items:center;color:var(--t4)">›</div>');
        const sel = COCK_NODES[state.selNode] || COCK_NODES[3];
        const detailCard = W.card({
          title: `${sel.name}`,
          meta: `阶段 ${state.selNode + 1}/6`,
          icon: 'box',
          end: W.badge(statuses[state.selNode] === 'done' ? 'pass' : statuses[state.selNode] === 'run' ? 'working' : 'queued', statuses[state.selNode] === 'done' ? 'success' : statuses[state.selNode] === 'run' ? 'pending' : 'neutral'),
          body:
            W.kv([
              ['尝试次数', String(sel.attempts || 1)],
              ['treeHash', W.html(`<span class="mk-tabular">${sel.th}</span>`)],
              ['节点成本', sel.cost],
            ], '76px') +
            `<div class="mk-codebox" style="font-size:11.5px">${W.esc(sel.io)}</div>` +
            `<div class="mk-muted" style="font-size:12px;line-height:18px">${W.esc(sel.note)}</div>`,
        });
        const traceCard = W.card({
          title: '最近运行 trace',
          meta: '结构化事件 · 非原始 JSON dump',
          icon: 'activity',
          body: `<div class="mk-steps">
            <div class="mk-step done"><span class="mk-muted mk-tabular">14:32:08</span><span>worktree.treehash.computed</span><span class="mk-muted mk-tabular">e6b2d91</span></div>
            <div class="mk-step done"><span class="mk-muted mk-tabular">14:32:11</span><span>device.lease.acquired</span><span class="mk-muted">Workstation-iPhone-16 · token 3</span></div>
            <div class="mk-step done"><span class="mk-muted mk-tabular">14:33:40</span><span>evidence.recorded</span><span class="mk-tone-ok">iOS pass · treeHash 匹配</span></div>
            <div class="mk-step active"><span class="mk-muted mk-tabular">14:34:02</span><span>ui.action.dispatched</span><span class="mk-tone-accent">Android pull-refresh · 断言中</span></div>
          </div>`,
        });
        body = `<div class="mk-cockpit-dag">${nodesHtml}</div><div style="display:grid;grid-template-columns:minmax(0,1fr) minmax(0,1.1fr);gap:14px;align-items:start">${detailCard}${traceCard}</div>`;
      } else if (state.tab === 'units') {
        const rows = [
          ['WU-1 · Feed 下拉刷新绑定', 'omp RPC', W.html(W.soft('已完成', 'ok')), W.html(`<span class="mk-tabular">$0.84</span>`), 'e6b2d91'],
          ['WU-2 · 骨架屏占位视图', 'ACP Claude', W.html(W.soft('已完成', 'ok')), W.html(`<span class="mk-tabular">$0.58</span>`), 'e6b2d91'],
          ['WU-3 · iOS 模拟器验收', 'UiDriver', W.html(statuses[3] === 'run' || statuses[3] === 'done' ? W.soft('pass', 'ok') : W.soft('待执行')), W.html(`<span class="mk-tabular">$0.42</span>`), 'e6b2d91'],
          ['WU-4 · Android 模拟器验收', 'UiDriver', W.html(statuses[3] === 'done' ? W.soft('pass', 'ok') : W.soft('运行中', 'accent')), W.html(`<span class="mk-tabular">$0.31</span>`), 'e6b2d91'],
          ['WU-5 · Draft MR + CI 绿', 'ForgeProvider', W.html(statuses[5] === 'done' ? W.soft('CI 绿', 'ok') : W.soft('等待', '')), W.html('<span class="mk-tabular">$0.00</span>'), '—'],
        ];
        body = `<div class="mk-muted-note">可并行 WorkUnit 的预计改动文件不相交（plan 校验器保证）；点击行查看详情卡。</div>` + W.table({
          widths: ['minmax(220px,2fr)', '110px', '100px', '90px', '100px'],
          headers: ['WorkUnit', '执行者', '状态', '成本', 'treeHash'],
          rows,
          selectedIdx: state.selRow,
          act: 'ck-sel-row',
        }) + W.card({
          title: ['WU-1 · Feed 下拉刷新绑定', 'WU-2 · 骨架屏占位视图', 'WU-3 · iOS 模拟器验收', 'WU-4 · Android 模拟器验收', 'WU-5 · Draft MR + CI 绿'][state.selRow],
          icon: 'file',
          body: W.kv([
            ['protectedPaths', W.html(W.soft('Tests/FeedAcceptanceTests.swift', 'warn'))],
            ['验收门禁', 'anti-cheat 扫描 diff 未触碰受保护测试文件'],
            ['交付策略', '推送到 workstation/<slug> 分支后创建 Draft MR'],
          ], '104px'),
        });
      } else {
        body = W.card({
          title: 'WorkflowEvent 语义渲染',
          meta: 'schemaVersion: 1 · 按事件类型渲染图标、徽章与摘要',
          icon: 'list',
          body: `<div class="mk-steps">
            ${[
              ['14:31:02', 'task.created', '任务创建 · 预算 $20 · A3', 'neutral'],
              ['14:31:50', 'acceptance.frozen', '验收契约 v1 冻结 · 4 条标准 · 1 条 protectedPath', 'accent'],
              ['14:37:54', 'evidence.stale_marked', '旧证据（treeHash a91f4c2）因代码变更标 stale', 'warning'],
              ['14:38:12', 'driver.switched', 'Reviewer 子代理用只读 ACP 打开 · 主 Writer 仍归 omp', 'accent'],
              ['14:41:20', 'device.quarantined', 'workstation_pixel_8 健康探测超时进入 quarantine → 自动换机', 'warning'],
              ['14:41:55', 'lease.acquired', '新模拟器租约获取成功 · fencingToken=2', 'success'],
            ]
              .map((e) => `<div class="mk-step done"><span class="mk-muted mk-tabular" style="width:64px;flex:none">${e[0]}</span><span style="min-width:190px;flex:none">${W.badge(e[1], e[3])}</span><span>${W.esc(e[2])}</span></div>`)
              .join('')}
          </div>`,
        });
      }

      return `<div class="mk-cockpit sf-region sf-sans" data-mock-root="tsp-cockpit">
        <div class="mk-pane-head" style="height:38px">${M().ico('terminal', 'ico sm')}<span class="ttl">Workflow Cockpit</span><span class="mk-muted">role: workstation.cockpit · mode: screen · font: sans</span><span class="sp"></span>${W.badge(state.paused ? 'state=idle' : 'state=working', state.paused ? 'neutral' : 'pending')}<span class="mk-muted">closable: true</span></div>
        <div class="mk-cockpit-main">
          <div class="sf-row" style="justify-content:space-between"><div class="mk-mc-title" style="font-size:15px">Feed 下拉刷新与双端验证</div><span class="mk-muted" style="font-size:12px">worktree workstation/feed-refresh · 键盘 [ / ] 切视图 · p 暂停</span></div>
          ${statsHtml}
          ${tabBar}
          ${body}
          <div style="display:grid;grid-template-columns:1.2fr 1fr;gap:14px;align-items:start">
            ${W.card({
              title: '设备租约占用',
              meta: 'DeviceBroker · 只含 ownedByWorkstation 实例',
              icon: 'smartphone',
              body: W.kv([
                ['Workstation-iPhone-16', W.html(M().badge('持有租约 · token 3', 'success'))],
                ['workstation_pixel_8', W.html(statuses[3] === 'done' ? M().badge('已释放', 'neutral') : M().badge('使用/重建中', 'pending'))],
                ['用户个人设备', W.html(M().badge('U0 保护 · 未触碰', 'neutral'))],
              ], '112px'),
            })}
            ${W.card({
              title: '预算与自修护栏',
              icon: 'shield',
              body: `<div style="display:flex;justify-content:space-between;font-size:12px"><span>总预算消耗</span><span class="mk-tabular">${shift > 2 ? '$3.68' : '$2.95'} / $20.00</span></div>${W.meter(shift > 2 ? 18.4 : 14.7, '')}<div class="mk-muted" style="font-size:12px;margin-top:4px">代码自修轮次：${Math.min(3, 1 + Math.floor(shift / 3))} / 3 · infra 重试不计入此轮次 · 停滞断路器待命</div>`,
            })}
          </div>
        </div>
        <div class="mk-cockpit-foot"><span>j/k 选择节点 · enter 查看 artifact · p 暂停/继续 · r 重试当前阶段 · [ / ] 切换视图</span><span>ESC 7501 program status 驱动关闭确认 · TSP v1</span></div>
      </div>`;
    },
  });

  // =====================================================================
  // Mockup 4: Remote Web Approval (Mobile 390x844 + Desktop Browser, synced)
  // =====================================================================
  function initialWebState(params = {}) {
    return {
      layout: params.layout || 'pair',
      canSubmit: params.canSubmit === '1',
      sseOnline: params.sse !== '0',
      tab: params.tab || 'gates',
      selectedGateId: 'wg1',
      mobileTaskId: null,
      selectedTaskId: 't1',
      confirmGateId: null,
      noteMap: {},
      forcedDeny: false,
      toast: params.toast || '',
      gates: [
        { id: 'wg1', title: '允许 push 任务分支到远端 origin', risk: 'high', riskText: '高风险 · 写外部系统', taskTitle: 'Feed 下拉刷新与骨架屏', desc: 'git push -u origin workstation/feed-refresh-e6b2。仅允许 workstation/* 前缀分支，非快进更新会被 Policy 拒绝。', timeout: '08:42', status: 'open', resolutionText: '' },
        { id: 'wg2', title: '允许清理重建 workstation_pixel_8 模拟器', risk: 'low', riskText: '低风险 · 仅自有池', taskTitle: 'Android 深链路由修复', desc: '已核验 ownedByWorkstation=true 且归属快照匹配。擦除后会重建干净实例。', timeout: '11:05', status: 'open', resolutionText: '' },
      ],
      tasks: [
        { id: 't1', title: 'Feed 下拉刷新与骨架屏', th: 'e6b2d91', cost: '$1.86', st: 'CI 绿 · 待人工合并', stCls: 'ok', driver: 'omp · RPC', budgetPct: 9 },
        { id: 't2', title: 'Android 深链路由修复', th: '2bd19c0', cost: '$0.94', st: '等待 Gate 审批', stCls: 'warn', driver: 'ACP · Claude', budgetPct: 6 },
      ],
      newDraft: { title: '', budget: '15' },
    };
  }

  function webScopes(state) {
    const s = ['gate:read', 'gate:resolve', 'task:read'];
    if (state.canSubmit) s.push('task:submit');
    return s;
  }

  function resolveWebGate(state, id, choice) {
    const g = state.gates.find((x) => x.id === id);
    if (!g) return;
    if (g.status !== 'open') {
      state.toast = `幂等命中：Gate 已是「${g.status === 'approved' ? '已批准' : '已拒绝'}」状态，返回首次 resolution，未重复执行副作用。`;
      return;
    }
    g.status = choice === 'approve' ? 'approved' : 'rejected';
    const note = (state.noteMap[id] || '').trim();
    g.resolutionText = `${g.status === 'approved' ? '已批准' : '已拒绝'} · actor = principal_remote_web${note ? ` · 备注：${note}` : ''}`;
    state.confirmGateId = null;
    const openCount = state.gates.filter((x) => x.status === 'open').length;
    state.toast = `审批决议已提交 Core（Idempotency-Key 去重）· 手机与桌面已同步，剩余 ${openCount} 项待处理`;
  }

  function webGateActionButtons(state, g, isMobile) {
    const W = M();
    const btnCls = isMobile ? 'mk-touch-btn' : 'sf-button';
    const wrapBtn = (label, act, primary, danger, extra = '') =>
      isMobile
        ? `<button type="button" class="${btnCls}${primary ? ' primary' : danger ? ' danger' : ''}" data-act="${act}" ${extra}>${W.esc(label)}</button>`
        : W.btn(label, act, { size: '', variant: primary ? 'primary' : danger ? 'danger' : '', extra });

    if (g.status !== 'open') {
      const ok = g.status === 'approved';
      return `<div class="mk-inline-note ${ok ? 'ok' : 'warn'}">${W.esc(g.resolutionText)}</div>
        <div style="display:flex;gap:8px;flex-wrap:wrap;margin-top:4px">${wrapBtn('重放相同请求（验证幂等）', 'web-replay', false, false, `data-id="${g.id}"`)}</div>`;
    }

    if (state.confirmGateId === g.id) {
      return `<div class="mk-inline-note warn" style="display:flex;flex-direction:column;gap:8px">
        <div style="font-weight:600">确认批准这个高风险外部写操作？</div>
        <div>将通过 HTTPS + CSRF 提交到 Core，并写入 actor 身份与审计日志。操作不可自动撤回，但可随时在 GitLab 关闭 MR。</div>
        <input class="mk-touch-input" data-web-note="${g.id}" aria-label="审批备注（可选）" placeholder="审批备注（可选）" value="${W.esc(state.noteMap[g.id] || '')}" style="min-height:38px;font-size:13px"/>
        <div style="display:flex;gap:8px;flex-wrap:wrap">${wrapBtn('确认批准', 'web-confirm-yes', true, false, `data-id="${g.id}"`)}${wrapBtn('再想想', 'web-confirm-no')}</div>
      </div>`;
    }

    return `<div style="display:flex;gap:8px;flex-wrap:wrap">${wrapBtn('批准', 'web-ask-approve', true, false, `data-id="${g.id}"`)}${wrapBtn('拒绝', 'web-reject', false, true, `data-id="${g.id}"`)}</div>`;
  }

  function renderMobileWeb(state) {
    const W = M();
    const openCount = state.gates.filter((g) => g.status === 'open').length;
    const scopes = webScopes(state);

    let content = '';
    if (state.tab === 'gates') {
      content = `
        <div class="mk-muted" style="font-size:12px;line-height:17px">同一 Gate 先到先得：在 Tern、电脑网页或这里任何一端处理，其余端自动刷新。</div>
        ${state.gates
          .map((g) => {
            return `<div class="sf-card" style="padding-bottom:12px">
              <div class="sf-card-head" style="align-items:flex-start;min-height:44px">
                <div class="sf-head" style="white-space:normal;font-weight:600;font-size:14px;line-height:19px">${W.esc(g.title)}</div>
                ${g.status === 'open' ? W.badge(g.risk === 'high' ? '高风险' : '低风险', g.risk === 'high' ? 'warning' : 'accent') : W.badge(g.status === 'approved' ? '已批准' : '已拒绝', g.status === 'approved' ? 'success' : 'error')}
              </div>
              <div class="sf-card-body" style="padding-left:12px">
                <div class="mk-muted" style="font-size:12px">来自任务：${W.esc(g.taskTitle)} · ${g.status === 'open' ? `${g.timeout} 后安全暂停` : '已结束'}</div>
                <div style="font-size:13px;line-height:19px;color:var(--t1)">${W.esc(g.desc)}</div>
                ${webGateActionButtons(state, g, true)}
              </div>
            </div>`;
          })
          .join('')}`;
    } else if (state.tab === 'tasks') {
      if (state.mobileTaskId) {
        const t = state.tasks.find((x) => x.id === state.mobileTaskId) || state.tasks[0];
        content = `
          <div><button type="button" class="mk-touch-btn" data-act="web-back-tasks" style="min-height:36px;padding:0 8px">${W.ico('chevron-left', 'ico sm')} 任务列表</button></div>
          <div class="sf-card">
            <div class="sf-card-head"><div class="sf-head" style="font-weight:600">${W.esc(t.title)}</div>${W.badge(t.st.split(' ')[0], t.stCls === 'ok' ? 'success' : 'warning')}</div>
            <div class="sf-card-body" style="padding-left:12px">
              ${W.kv([['状态', t.st], ['代码 treeHash', W.html(`<span class="mk-tabular">${t.th}</span>`)], ['模型花费', t.cost], ['驱动', t.driver]], '86px')}
              <div style="font-size:12px;color:var(--t3)">预算使用</div>${W.meter(t.budgetPct, 'ok')}
            </div>
          </div>
          <div class="sf-card">
            <div class="sf-card-head"><div class="sf-head" style="font-weight:600">iOS 模拟器通过证据</div>${W.badge('treeHash 匹配', 'success')}</div>
            <div class="sf-card-body" style="padding-left:12px"><div class="mk-shot-frame" style="max-width:240px;margin:0 auto">${W.iosShotSvg()}</div><div class="mk-muted" style="font-size:12px;margin-top:8px">截图来自 CAS 鉴权代理接口，非公开链接；点击可放大查看原图。</div></div>
          </div>`;
      } else {
        content = `<div class="mk-flat-list">${state.tasks
          .map(
            (t) =>
              `<button type="button" class="mk-flat-row" data-act="web-open-task" data-id="${t.id}"><span class="mk-dot ${t.stCls}" style="align-self:center"></span><div style="flex:1;min-width:0"><div style="font-size:14px;font-weight:550;color:var(--t1)">${W.esc(t.title)}</div><div class="mk-muted" style="font-size:12px;margin-top:3px">${W.esc(t.driver)} · treeHash <span class="mk-tabular">${t.th}</span></div></div><div style="text-align:right"><div style="font-size:12px;color:var(--${t.stCls === 'ok' ? 'ok-ink' : 'warn-ink'})">${W.esc(t.st)}</div><div class="mk-muted" style="font-size:11.5px;margin-top:3px">${t.cost}</div></div>${W.ico('chevron-right', 'ico sm mk-muted')}</button>`
          )
          .join('')}</div>`;
      }
    } else {
      // New task form (scope-aware)
      content = `<div class="sf-card"><div class="sf-card-body" style="padding:12px;display:flex;flex-direction:column;gap:12px">
        <div><label for="mkWebMobTitle" style="display:block;font-size:12.5px;font-weight:550;margin-bottom:6px">任务目标</label><textarea id="mkWebMobTitle" class="mk-touch-input" data-web-new="title" placeholder="例如：给订单列表加筛选并在 iOS 模拟器验证">${W.esc(state.newDraft.title)}</textarea></div>
        <div><div style="font-size:12.5px;font-weight:550;margin-bottom:4px">目标仓库与基线分支</div><div style="font-size:14px;color:var(--t2)">demo/trade-feed · main</div><div class="mk-muted" style="font-size:11.5px;margin-top:2px">按权限预填的工作区（只读身份用静态文字展示，不用假输入框）</div></div>
        <div><label for="mkWebMobBudget" style="display:block;font-size:12.5px;font-weight:550;margin-bottom:6px">预算硬上限（USD）</label><input id="mkWebMobBudget" class="mk-touch-input" data-web-new="budget" value="${W.esc(state.newDraft.budget)}"/></div>
        ${state.canSubmit ? `<button type="button" class="mk-touch-btn primary" data-act="web-submit-task">提交任务到 Core</button>` : `<div class="mk-inline-note">当前会话 scopes 为 <strong>gate:read, gate:resolve, task:read</strong>，不包含 <strong>task:submit</strong>。为保护任务配额与预算，此按钮保持禁用——可在设计稿工具栏开启「task:submit」预览提权后的效果。</div><button type="button" class="mk-touch-btn" data-act="web-try-deny">尝试强行提交（查看 403 响应）</button>`}
        ${state.forcedDeny ? `<div class="sf-card" style="background:var(--bad-tint)"><div class="sf-card-body" style="padding:10px 12px"><div style="font-weight:600;color:var(--bad-ink);font-size:13px">403 Forbidden · POLICY_DENIED</div><div style="font-size:12px;color:var(--t1);margin-top:4px">缺少 requiredScope: task:submit。本次尝试未创建任何任务，已写入 remote_audit_log（outcome = deny，凭证字段已脱敏）。</div></div></div>` : ''}
      </div></div>`;
    }

    return `<div class="mk-phone sf-region sf-sans">
      <div class="mk-phone-screen">
        <div class="mk-ios-status"><span>9:41</span><span class="mk-ios-island"></span><span style="display:inline-flex;align-items:center;gap:5px;font-size:11px;font-weight:600"><span>5G</span><svg width="16" height="12" viewBox="0 0 16 12" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" aria-hidden="true"><path d="M2 9.5v1M5 7.5v3M8 5v5.5M11 2.5v8"/></svg><svg width="20" height="10" viewBox="0 0 22 11" fill="none" stroke="currentColor" aria-hidden="true"><rect x="0.8" y="0.8" width="18" height="9.4" rx="2.5" stroke-width="1.2"/><rect x="2.6" y="2.6" width="12" height="5.8" rx="1.2" fill="currentColor" stroke="none"/><path d="M20 3.8v3.4" stroke-width="1.4" stroke-linecap="round"/></svg></span></div>
        <div class="mk-web-nav">
          <div class="mk-web-title-row"><div class="mk-web-title">${state.tab === 'gates' ? '审批' : state.tab === 'tasks' ? (state.mobileTaskId ? '任务详情' : '任务') : '新建任务'}</div><span class="mk-badge-soft ${state.sseOnline ? 'ok' : 'warn'}">${state.sseOnline ? 'SSE 已连接' : 'SSE 重连中…'}</span></div>
          <div class="mk-muted" style="font-size:11.5px;margin-top:5px">fragment 配对密钥已抹除 · scopes: ${scopes.join(', ')}</div>
        </div>
        <div class="mk-web-body">${content}</div>
        <div class="mk-web-tabbar">
          ${[
            { id: 'gates', label: `审批${openCount ? ` (${openCount})` : ''}`, icon: 'shield-check' },
            { id: 'tasks', label: '任务', icon: 'list' },
            { id: 'new', label: '新建', icon: 'plus' },
          ]
            .map((t) => `<button type="button" class="mk-web-tab${state.tab === t.id ? ' on' : ''}" data-act="web-tab" data-id="${t.id}">${W.ico(t.icon, 'ico')}<span>${t.label}</span></button>`)
            .join('')}
        </div>
        ${state.toast ? `<div class="mk-toast">${W.ico('check-circle', 'ico sm mk-tone-ok')}<span>${W.esc(state.toast)}</span></div>` : ''}
        <div style="position:absolute;bottom:7px;left:50%;transform:translateX(-50%);width:112px;height:4px;border-radius:2px;background:var(--t3);pointer-events:none"></div>
      </div>
    </div>`;
  }

  function renderDesktopWeb(state) {
    const W = M();
    const scopes = webScopes(state);
    const openCount = state.gates.filter((g) => g.status === 'open').length;
    let mainHtml = '';

    if (state.tab === 'gates') {
      const sel = state.gates.find((g) => g.id === state.selectedGateId) || state.gates[0];
      mainHtml = `
        <div class="mk-mc-head"><div><span class="mk-mc-title" style="font-size:17px">Gates 审批收件箱</span> <span class="mk-muted">· ${openCount} 个待处理</span></div>${W.badge(state.sseOnline ? 'SSE 实时同步' : '断线重连中', state.sseOnline ? 'success' : 'warning')}</div>
        ${state.toast ? `<div class="mk-inline-note ok">${W.esc(state.toast)}</div>` : ''}
        <div style="display:grid;grid-template-columns:minmax(0,1fr) 360px;gap:18px;align-items:start">
          ${W.table({
            widths: ['minmax(180px,2fr)', '120px', '110px'],
            headers: ['审批事项', '风险等级', '状态'],
            rows: state.gates.map((g) => [
              W.html(`<div style="font-weight:550;color:var(--t1)">${W.esc(g.title)}</div><div class="mk-muted" style="font-size:11.5px">${W.esc(g.taskTitle)}</div>`),
              W.html(W.badge(g.risk === 'high' ? '高' : '低', g.risk === 'high' ? 'warning' : 'accent')),
              W.html(g.status === 'open' ? W.soft('待审批', 'warn') : g.status === 'approved' ? W.soft('已批准', 'ok') : W.soft('已拒绝', 'bad')),
            ]),
            selectedIdx: state.gates.indexOf(sel),
            act: 'web-sel-gate',
          })}
          ${W.card({
            title: sel.title,
            icon: 'shield',
            end: W.badge(sel.status === 'open' ? 'open' : sel.status, sel.status === 'open' ? 'warning' : sel.status === 'approved' ? 'success' : 'error'),
            body:
              `<div style="font-size:13px;line-height:19px">${W.esc(sel.desc)}</div>` +
              W.kv([['所属任务', sel.taskTitle], ['超时策略', `pause_safe（${sel.timeout}）`], ['会话主体', 'principal_web_device']], '86px') +
              webGateActionButtons(state, sel, false),
          })}
        </div>`;
    } else if (state.tab === 'tasks') {
      const sel = state.tasks.find((t) => t.id === state.selectedTaskId) || state.tasks[0];
      mainHtml = `
        <div class="mk-mc-head"><div><span class="mk-mc-title" style="font-size:17px">任务与验证证据</span></div><span class="mk-muted">只读投影 · 数据来自 Core EventStore</span></div>
        <div style="display:grid;grid-template-columns:minmax(0,1fr) 330px;gap:18px;align-items:start">
          ${W.table({
            widths: ['minmax(170px,1.8fr)', '100px', '96px'],
            headers: ['任务', '花费', '状态'],
            rows: state.tasks.map((t) => [t.title, W.html(`<span class="mk-tabular">${t.cost}</span>`), W.html(W.soft(t.st, t.stCls))]),
            selectedIdx: state.tasks.indexOf(sel),
            act: 'web-sel-task',
          })}
          ${W.card({
            title: sel.title,
            icon: 'box',
            body: W.kv([['treeHash', W.html(`<span class="mk-tabular">${sel.th}</span>`)], ['Driver', sel.driver], ['当前状态', sel.st]], '80px') + `<div class="mk-shot-frame" style="margin-top:4px">${W.iosShotSvg()}</div>`,
          })}
        </div>`;
    } else {
      mainHtml = `
        <div class="mk-mc-head"><div><span class="mk-mc-title" style="font-size:17px">提交新任务</span></div></div>
        <div style="max-width:560px">${W.card({
          body:
            `<div style="display:flex;flex-direction:column;gap:12px">
              <div><label for="mkWebDeskTitle" class="mk-muted" style="display:block;font-size:12px;margin-bottom:6px">任务目标</label><input id="mkWebDeskTitle" class="mk-touch-input" data-web-new="title" value="${W.esc(state.newDraft.title)}" placeholder="一句话描述要交付的功能与验收期望"/></div>
              <div class="sf-kv"><div class="sf-kv-item"><span class="sf-kv-k">目标仓库</span><span class="sf-kv-v">demo/trade-feed（main 基线）</span></div><div class="sf-kv-item"><span class="sf-kv-k">当前 scopes</span><span class="sf-kv-v">${scopes.join(', ')}</span></div></div>
              ${state.canSubmit ? W.btn('提交任务', 'web-submit-task', { variant: 'primary', size: '' }) : `<div class="mk-inline-note">缺少 task:submit scope（可在上方工具栏开启模拟提权）。</div>${W.btn('模拟强发请求查看 403', 'web-try-deny')}`}
              ${state.forcedDeny ? `<div class="mk-inline-note warn">403 POLICY_DENIED · 缺少 requiredScope: task:submit · 未创建任务，已写审计日志</div>` : ''}
            </div>`,
        })}</div>`;
    }

    return `<div class="mk-browser sf-region sf-sans">
      <div class="mk-browser-bar">${W.ico('lock', 'ico sm mk-muted')}<div class="mk-url-bar">https://workstation.internal/${state.tab} <span class="mk-badge-soft ok" style="font-size:10px">无 token query · #t= 已抹除</span></div><span class="mk-muted" style="font-size:11.5px">桌面浏览器预览</span></div>
      <div class="mk-web-desk-body">
        <aside class="mk-web-desk-side">
          <div class="mk-sb-sec"><span>远程审批工作台</span></div>
          <div class="mk-sb-row${state.tab === 'gates' ? ' sel' : ''}" data-act="web-tab" data-id="gates">${W.ico('shield-check', 'ico sm')}<span class="lbl">Gates 审批</span><span class="mk-badge-soft warn">${openCount}</span></div>
          <div class="mk-sb-row${state.tab === 'tasks' ? ' sel' : ''}" data-act="web-tab" data-id="tasks">${W.ico('list', 'ico sm')}<span class="lbl">任务与证据</span></div>
          <div class="mk-sb-row${state.tab === 'new' ? ' sel' : ''}" data-act="web-tab" data-id="new">${W.ico('plus', 'ico sm')}<span class="lbl">新建任务</span></div>
          <div style="margin-top:auto;padding:10px;border-top:1px solid var(--l1)">
            <div class="mk-muted" style="font-size:11.5px;margin-bottom:6px">当前会话权限（Cookie + CSRF）</div>
            <div class="mk-chip-wrap">${scopes.map((s) => W.soft(s, 'accent')).join('')}</div>
          </div>
        </aside>
        <div class="mk-web-desk-main">${mainHtml}</div>
      </div>
    </div>`;
  }

  globalThis.WORKSTATION_MOCKUPS.push({
    id: 'remote-web',
    title: '远程 Web 审批与任务端（手机 390×844 与桌面同步）',
    shortTitle: '远程 Web 审批端',
    group: 'mock',
    badge: 'Web 设计稿（M5）',
    lead: '对应 M5-WUI-01（clients/web 原生 ES Module，无打包器）与 M5-WAP-01（web-remote API）。手机与桌面两个预览共享同一份会话状态：在任意一端批准 Gate，另一端立刻同步——直观演示「先到先得、幂等防重、最小 scope」的远程体验。',
    badges: ['#t= fragment 换 Cookie 后抹除', '内联确认不用居中弹窗', 'touch 目标 ≥44px'],
    nativeWidth: 1398,
    nativeHeight: 900,
    widthFitOnly: true,
    dynamicWidth: (state) => (state.layout === 'phone' ? 390 : state.layout === 'desktop' ? 980 : 1398),
    notes: [
      ['对应实现', 'clients/web/src/views/{gates,tasks,task-detail,new-task}.js + reducer.js（纯状态机 node --test 单测）'],
      ['安全契约', 'Cookie HttpOnly + SameSite=Strict + X-CSRF-Token + Idempotency-Key；actorPrincipalId 只从 session 取；默认无 task:submit'],
      ['交互试试', '点「批准」高风险 Gate 看内联二次确认（非弹窗）；批准后看另一端的实时同步；点「重放相同请求」看幂等保护；开启 task:submit 开关试新建任务'],
    ],
    createState(params = {}) {
      return initialWebState(params);
    },
    renderToolbar(state) {
      const W = M();
      return `
        <span class="lbl">预览布局</span>${W.seg([{ id: 'pair', label: '手机 + 桌面并排' }, { id: 'phone', label: '仅手机 390' }, { id: 'desktop', label: '仅桌面浏览器' }], state.layout, 'web-layout')}
        <span class="dl-tb-sep"></span>
        ${W.btn(state.canSubmit ? '✓ 已授权 task:submit scope' : '模拟授予 task:submit scope', 'web-toggle-scope', { variant: state.canSubmit ? 'primary' : '', on: state.canSubmit })}
        ${W.btn(state.sseOnline ? 'SSE：在线' : 'SSE：重连中', 'web-toggle-sse', { variant: 'quiet' })}`;
    },
    action(state, act, ds) {
      if (act === 'web-layout') {
        state.layout = ds.id;
        return true;
      }
      if (act === 'web-toggle-scope') {
        state.canSubmit = !state.canSubmit;
        state.forcedDeny = false;
        return true;
      }
      if (act === 'web-toggle-sse') {
        state.sseOnline = !state.sseOnline;
        state.toast = state.sseOnline ? 'SSE 已恢复连接，断线期间的事件已通过游标补拉。' : 'SSE 连接已断开：界面显示重连状态，操作仍可通过 HTTPS 提交。';
        return true;
      }
      if (act === 'web-tab') {
        state.tab = ds.id;
        state.mobileTaskId = null;
        return true;
      }
      if (act === 'web-ask-approve') {
        const g = state.gates.find((x) => x.id === ds.id);
        if (!g) return false;
        if (g.risk === 'high') {
          state.confirmGateId = state.confirmGateId === ds.id ? null : ds.id;
          return true;
        }
        resolveWebGate(state, ds.id, 'approve');
        return true;
      }
      if (act === 'web-confirm-yes') {
        resolveWebGate(state, ds.id, 'approve');
        return true;
      }
      if (act === 'web-confirm-no') {
        state.confirmGateId = null;
        return true;
      }
      if (act === 'web-reject') {
        resolveWebGate(state, ds.id, 'reject');
        return true;
      }
      if (act === 'web-replay') {
        resolveWebGate(state, ds.id, 'approve');
        return true;
      }
      if (act === 'web-sel-gate') {
        state.selectedGateId = state.gates[Number(ds.idx)]?.id || state.selectedGateId;
        return true;
      }
      if (act === 'web-open-task') {
        state.mobileTaskId = ds.id;
        state.selectedTaskId = ds.id;
        return true;
      }
      if (act === 'web-back-tasks') {
        state.mobileTaskId = null;
        return true;
      }
      if (act === 'web-sel-task') {
        state.selectedTaskId = state.tasks[Number(ds.idx)]?.id || state.selectedTaskId;
        return true;
      }
      if (act === 'web-try-deny') {
        state.forcedDeny = true;
        return true;
      }
      if (act === 'web-submit-task') {
        if (!state.canSubmit) {
          state.forcedDeny = true;
          return true;
        }
        const title = (state.newDraft.title || '').trim() || '未命名移动端任务';
        const id = `t${state.tasks.length + 1}`;
        state.tasks.unshift({ id, title, th: '待计算', cost: '$0.00', st: '已提交 · 待领取 worktree', stCls: 'warn', driver: '待调度', budgetPct: 0 });
        state.selectedTaskId = id;
        state.mobileTaskId = id;
        state.tab = 'tasks';
        state.newDraft.title = '';
        state.toast = `已提交任务「${title.slice(0, 18)}」（commandId 去重保护）`;
        return true;
      }
      return false;
    },
    beforeRefresh(state, rootEl) {
      rootEl.querySelectorAll('[data-web-note]').forEach((el) => {
        state.noteMap[el.getAttribute('data-web-note')] = el.value;
      });
      rootEl.querySelectorAll('[data-web-new]').forEach((el) => {
        state.newDraft[el.getAttribute('data-web-new')] = el.value;
      });
    },
    render(state) {
      if (state.layout === 'phone') return `<div style="width:390px;margin:0 auto">${renderMobileWeb(state)}</div>`;
      if (state.layout === 'desktop') return renderDesktopWeb(state);
      return `<div class="mk-web-pair">${renderMobileWeb(state)}${renderDesktopWeb(state)}</div>`;
    },
  });

  // =====================================================================
  // Mockup 5: omp Native TSP Session + Rewind
  // =====================================================================
  globalThis.WORKSTATION_MOCKUPS.push({
    id: 'omp-native',
    title: 'omp 原生 TSP 会话与 checkpoint rewind 设计稿',
    shortTitle: 'omp 原生 TSP 会话',
    group: 'mock',
    badge: '主力 harness 原生体验',
    lead: 'omp 在 Tern 里本身就讲 TSP（role:"omp.session" 内联聊天 surface）。此稿展示 omp 主力会话在 Tern 里的原生视觉（聊天 main + composer dock + 圆角 model selector pill 官方 carve-out），以及 omp.rewind 快照选择器交互。',
    badges: ['零插件重写 omp UI', 'TSP chat:true 原生聊天样式', 'omp.rewind 快照恢复'],
    nativeWidth: 1080,
    nativeHeight: 820,
    notes: [
      ['为何 omp 体验最好', 'omp 自己输出 TSP（omp.session / omp.rewind），由 tern-surface 直接渲染为原生组件，不需要我们封装聊天 UI'],
      ['与 Core 托管模式的关系', '此 pane 是用户直接手开的 omp（Core 可用 observed 模式只读 tail）；Core 托管任务则用 OmpRpcDriver + ACP Facade 在原生聊天里呈现'],
      ['交互试试', '点工具栏「切换 rewind」打开快照列表，上下选择检查点后点「恢复所选快照」看历史里插入恢复分隔线'],
    ],
    createState(params = {}) {
      return {
        rewindOpen: params.rewind === '1',
        selRewind: 1,
        restores: [],
        extraMsgs: [],
        checkpoints: [
          { id: '#4', label: 'Edit PullRefreshController.swift 之前', files: '2 文件 · +48 −12', th: 'e6b2d91', time: '14:33:12' },
          { id: '#3', label: '首次本地单测运行之前', files: '无未提交改动', th: '7c41ab2', time: '14:30:45' },
          { id: '#2', label: '计划确认（Plan v1）之后', files: '无文件变更', th: 'a91f4c2', time: '14:28:03' },
          { id: '#1', label: '会话开始（原始 HEAD）', files: '干净工作区', th: '19bd02f', time: '14:26:10' },
        ],
      };
    },
    renderToolbar(state) {
      const W = M();
      return `${W.btn(state.rewindOpen ? '关闭 omp.rewind 快照列表' : '打开 omp.rewind 快照列表', 'omp-toggle-rewind', { variant: state.rewindOpen ? 'primary' : '' })}${W.btn('切回 Tern 桌面全景', 'omp-goto-desktop', { variant: 'quiet' })}`;
    },
    action(state, act, ds, host) {
      if (act === 'omp-toggle-rewind') {
        state.rewindOpen = !state.rewindOpen;
        return true;
      }
      if (act === 'omp-sel-rw') {
        state.selRewind = Number(ds.idx);
        return true;
      }
      if (act === 'omp-restore') {
        const c = state.checkpoints[state.selRewind];
        state.restores.unshift({ id: c.id, th: c.th, label: c.label });
        state.rewindOpen = false;
        return true;
      }
      if (act === 'omp-goto-desktop') {
        host.openMock('tern-desktop');
        return false;
      }
      return false;
    },
    onComposerSend(state, text) {
      state.extraMsgs.push(text);
      return true;
    },
    render(state) {
      const W = M();
      const rewindPanel = state.rewindOpen
        ? `<div style="margin:0 12px 8px;border-radius:12px;background:var(--bg-4);box-shadow:inset 0 0 0 1px var(--l3),var(--pop-shadow);padding:8px">
            <div style="display:flex;align-items:center;justify-content:space-between;padding:2px 6px 8px"><span style="font-weight:600;font-size:13px">Rewind to checkpoint（omp.rewind surface）</span><span class="mk-muted" style="font-size:11.5px">↑↓ 选择 · Enter 恢复 · Esc 取消</span></div>
            ${state.checkpoints.map((c, i) => `<button type="button" class="mk-rewind-row${state.selRewind === i ? ' sel' : ''}" data-act="omp-sel-rw" data-idx="${i}">${W.ico('git-branch', 'ico sm')}<span style="flex:1"><strong>${c.id}</strong> · ${W.esc(c.label)}<span class="mk-muted" style="display:block;font-size:11.5px;margin-top:2px">${W.esc(c.files)} · treeHash <span class="mk-tabular">${c.th}</span></span></span><span class="mk-muted mk-tabular" style="font-size:11.5px">${c.time}</span></button>`).join('')}
            <div style="display:flex;justify-content:flex-end;gap:6px;padding:8px 4px 2px;border-top:1px solid var(--l1);margin-top:6px">${W.btn('取消', 'omp-toggle-rewind', { variant: 'quiet' })}${W.btn('恢复所选快照', 'omp-restore', { variant: 'primary' })}</div>
          </div>`
        : '';

      const restoreLines = state.restores.map((r) => `<div class="mk-rule-note">${W.ico('rotate-ccw', 'ico sm')} 已恢复到检查点 ${r.id}（treeHash ${r.th}）· 代码已回滚，会话记录保留引用</div>`).join('');

      const extraMsgs = state.extraMsgs
        .map((m) => `<div class="mk-msg-user"><div class="mk-user-bubble">${W.esc(m)}</div></div><div class="mk-msg"><div class="mk-avatar">${W.ico('bot', 'ico sm')}</div><div><div class="mk-msg-head"><span class="mk-msg-author">omp</span><span class="mk-msg-time">TSP chat stream</span></div><div class="mk-msg-body"><div class="mk-prose">收到。这是 omp 在 Tern pane 里原生输出的 TSP 流式回复（composer 的 send 事件直接交给 omp 处理，不经过插件沙箱）。</div></div></div></div>`)
        .join('');

      return `<div class="mk-window sf-region sf-sans" style="width:1080px;height:820px" data-mock-root="omp-native">
        <div class="mk-win-tabbar">
          <div class="mk-os-lights"><i></i><i></i><i></i></div>
          <div class="mk-win-tab on">${W.ico('terminal', 'ico sm')}<span class="t-label">omp · TSP 原生会话</span></div>
          <div class="mk-win-tab" data-act="omp-goto-desktop">${W.ico('message-square', 'ico sm')}<span class="t-label">ACP Facade 聊天（对照）</span></div>
          <span style="margin-left:auto;font-size:11.5px;color:var(--t3)">surface: inline · role: omp.session · chat: true · TSP over pty</span>
        </div>
        <div class="mk-pane" style="flex:1;min-height:0">
          <div class="mk-pane-head"><span class="mk-muted">clean pane：inline surface 存活时隐藏上方 shell 行 · TSP 支持 SSH / tern remote 透传</span><span class="sp"></span>${W.badge('observed 只读可被 Core 观测', 'info')}</div>
          <div class="mk-pane-body" data-scroll-key="omp" style="padding:14px 18px;display:flex;flex-direction:column;gap:10px">
            <div class="mk-msg-user"><div class="mk-user-bubble">帮我把 PullRefreshController 改成 async/await 风格，别引入额外依赖，保持现有测试全绿。</div></div>
            <div class="mk-msg"><div class="mk-avatar">${W.ico('bot', 'ico sm')}</div><div><div class="mk-msg-head"><span class="mk-msg-author">omp</span><span class="mk-msg-time">已读 3 个文件 · 无外部依赖</span></div><div class="mk-msg-body">
              <div class="mk-prose">控制器现在只有一处回调嵌套。我把它收敛为 <code>@MainActor</code> 的 <code>async throws</code> 方法，调用方用 <code>.refreshable</code> 原生 await，不需要第三方库。</div>
              <div class="mk-codebox"><span class="tk-t">final class</span> <span class="tk-f">PullRefreshController</span> {
  <span class="tk-k">private</span> <span class="tk-k">let</span> client: <span class="tk-t">QuoteClient</span>
  <span class="tk-k">func</span> <span class="tk-f">refresh</span>() <span class="tk-k">async</span> <span class="tk-k">throws</span> -&gt; [Quote] {
    <span class="tk-k">try await</span> client.latestFeed()
  }
}</div>
            </div></div></div>
            <div class="sf-tool card"><div class="sf-tool-head"><span class="sf-tool-ic">${W.ico('terminal')}</span><div class="sf-tool-line"><span class="sf-tool-title">bash</span><span class="sf-tool-target command">xcodebuild test -scheme Feed -destination 'platform=iOS Simulator,name=Workstation-iPhone-16'</span></div><span class="sf-tool-meta">18.4s · exit 0</span></div><div class="sf-tool-body"><div class="mk-tool-out">Test Suite 'FeedRefreshTests' passed · 42 tests, 0 failures</div></div></div>
            ${restoreLines}
            ${extraMsgs}
          </div>
          ${rewindPanel}
          <div class="mk-composer-wrap">
            <div class="mk-composer" style="border-radius:16px">
              <textarea data-composer="omp" aria-label="omp 原生会话输入框" placeholder="omp 原生输入框（发送走 composer send 事件）"></textarea>
              <div class="mk-composer-bar">
                <button type="button" class="mk-pill-select">${W.ico('cpu', 'ico sm')} sonnet-4.6</button>
                <button type="button" class="mk-pill-select">effort · high</button>
                <button type="button" class="mk-pill-select">mode · build</button>
                <span style="flex:1"></span>
                <span class="mk-muted" style="font-size:11.5px">treeHash e6b2d91 · $0.92</span>
                <button type="button" class="sf-button" data-size="sm" data-variant="primary" data-act="send-chat-omp" title="发送消息" aria-label="发送消息">${W.ico('send', 'ico sm')}</button>
              </div>
            </div>
          </div>
        </div>
      </div>`;
    },
  });

  // =====================================================================
  // MockHost: mounts controllers, toolbar, zoom, events, state preservation
  // =====================================================================
  class MockHost {
    constructor(opts) {
      this.toolbarEl = opts.toolbarEl;
      this.stageScroll = opts.stageScroll;
      this.notesEl = opts.notesEl;
      this.onNavigate = opts.onNavigate || (() => {});
      this.def = null;
      this.state = null;
      this.zoomFactor = 1; // multiplier over fit-width
      this.fitWidth = true;

      this.stageScroll.addEventListener('click', (e) => {
        const btn = e.target.closest('[data-act]');
        if (!btn || !this.def) return;
        if (btn.disabled) return;
        const act = btn.getAttribute('data-act');
        if (act === 'noop') return;
        this.beforeCaptureInputs();
        const changed = this.def.action(this.state, act, btn.dataset, this);
        if (changed !== false) this.refresh();
      });
      this.toolbarEl.addEventListener('click', (e) => {
        const btn = e.target.closest('[data-act]');
        if (!btn || !this.def) return;
        const act = btn.getAttribute('data-act');
        if (act === '__zoom-fit') {
          this.fitWidth = true;
          this.zoomFactor = 1;
          this.refresh();
          return;
        }
        if (act === '__zoom-in') {
          this.fitWidth = false;
          this.zoomFactor = Math.min(1.4, this.currentZoom() + 0.1);
          this.refresh();
          return;
        }
        if (act === '__zoom-out') {
          this.fitWidth = false;
          this.zoomFactor = Math.max(0.35, this.currentZoom() - 0.1);
          this.refresh();
          return;
        }
        const changed = this.def.action(this.state, act, btn.dataset, this);
        if (changed !== false) this.refresh();
      });

      window.addEventListener('keydown', (e) => {
        if (!this.def) return;
        const target = e.target;
        if (target && target.matches('textarea[data-composer]') && e.key === 'Enter' && !e.shiftKey) {
          e.preventDefault();
          const text = target.value.trim();
          if (!text) return;
          target.value = '';
          const which = target.getAttribute('data-composer');
          const handled = which === 'omp' ? this.def.onComposerSend && this.def.onComposerSend(this.state, text) : this.def.onComposerSend && this.def.onComposerSend(this.state, text);
          if (handled) this.refresh();
        } else if (target && target.matches('input[data-anno-input]') && e.key === 'Enter') {
          e.preventDefault();
          this.def.action(this.state, 'anno-send-reply', {}, this);
          this.refresh();
        } else if (target && target.matches('input[data-web-note]') && e.key === 'Enter') {
          e.preventDefault();
          const gid = target.getAttribute('data-web-note');
          this.state.noteMap[gid] = target.value;
          resolveWebGate(this.state, gid, 'approve');
          this.refresh();
        }
      });

      if (typeof ResizeObserver !== 'undefined') {
        this._ro = new ResizeObserver(() => {
          if (this.def && this.fitWidth) this.applyZoom();
        });
        this._ro.observe(this.stageScroll);
      }
    }

    openMock(id, params = {}) {
      this.onNavigate(id, params);
    }

    mount(def, params = {}) {
      this.def = def;
      this.state = def.createState(params);
      this.fitWidth = true;
      this.zoomFactor = 1;
      this.renderShell();
    }

    renderShell() {
      const d = this.def;
      this.toolbarEl.innerHTML = `<div class="mk-toolbar">${d.renderToolbar ? d.renderToolbar(this.state) : ''}<span class="dl-tb-sep"></span><span class="lbl">缩放</span>${root.WORKSTATION_MK.btn('适应视图', '__zoom-fit', { variant: this.fitWidth ? 'primary' : 'quiet' })}<button type="button" class="sf-button" data-size="sm" data-variant="quiet" data-act="__zoom-out" title="缩小" aria-label="缩小">−</button><span class="dl-zoom-label" data-zoom-label>100%</span><button type="button" class="sf-button" data-size="sm" data-variant="quiet" data-act="__zoom-in" title="放大" aria-label="放大">＋</button></div>`;

      this.notesEl.innerHTML = (d.notes || [])
        .map((n) => `<div class="dl-notes-item"><span class="dl-notes-k">${root.WORKSTATION_MK.esc(n[0])}</span><span>${root.WORKSTATION_MK.esc(n[1])}</span></div>`)
        .join('');
      this.refresh();
    }

    currentZoom() {
      return this.fitWidth ? this._computedFitZoom || 1 : this.zoomFactor;
    }

    applyZoom() {
      if (!this.canvasEl || !this.def) return;
      const nativeW = this.def.dynamicWidth ? this.def.dynamicWidth(this.state) : this.def.nativeWidth;
      const nativeH = this.def.dynamicHeight ? this.def.dynamicHeight(this.state) : this.def.nativeHeight;
      const availW = Math.max(280, this.stageScroll.clientWidth - 44);
      const availH = Math.max(280, this.stageScroll.clientHeight - 30);
      const fitK = this.def.widthFitOnly ? Math.min(1, availW / nativeW) : Math.min(1, availW / nativeW, nativeH ? availH / nativeH : 1);
      const k = this.fitWidth ? fitK : this.zoomFactor;
      this._computedFitZoom = fitK;
      this.canvasEl.style.zoom = k.toFixed(4);
      const lbl = this.toolbarEl.querySelector('[data-zoom-label]');
      if (lbl) lbl.textContent = `${Math.round(k * 100)}%`;
    }

    beforeCaptureInputs() {
      if (this.def.beforeRefresh) this.def.beforeRefresh(this.state, this.stageScroll);
      this.stageScroll.querySelectorAll('[data-note-for]').forEach((el) => {
        if (this.state.noteText !== undefined && el.getAttribute('data-note-for') === 'gate-push') this.state.noteText = el.value;
      });
      if (this.state.replyDraft !== undefined) {
        const inp = this.stageScroll.querySelector('[data-anno-input]');
        if (inp) this.state.replyDraft = inp.value;
      }
    }

    refresh() {
      if (!this.def) return;
      this.beforeCaptureInputs();
      // Save scroll positions by key
      const scrolls = {};
      this.stageScroll.querySelectorAll('[data-scroll-key]').forEach((el) => {
        scrolls[el.getAttribute('data-scroll-key')] = el.scrollTop;
      });
      const prevStageTop = this.stageScroll.scrollTop;

      let host = this.stageScroll.querySelector('.dl-mock-canvas-host');
      if (!host) {
        this.stageScroll.innerHTML = '<div class="dl-mock-canvas-host" style="width:100%"><div class="dl-mock-canvas"></div></div>';
        host = this.stageScroll.querySelector('.dl-mock-canvas-host');
      }
      const inner = host.querySelector('.dl-mock-canvas');
      inner.innerHTML = this.def.render(this.state);
      this.canvasEl = inner;

      this.stageScroll.querySelectorAll('[data-scroll-key]').forEach((el) => {
        const k = el.getAttribute('data-scroll-key');
        if (scrolls[k] !== undefined) el.scrollTop = scrolls[k];
      });
      this.stageScroll.scrollTop = prevStageTop;
      this.applyZoom();

      // If user selected a specific tool header collapse toggle: allow collapsing .sf-tool by clicking head (except buttons inside head)
      inner.querySelectorAll('.sf-tool.collapsible > .sf-tool-head').forEach((h) => h.addEventListener('click', () => {}));
    }
  }

  root.WORKSTATION_MockHost = MockHost;
})(globalThis);
