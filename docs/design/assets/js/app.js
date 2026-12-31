// Workstation Design Lab — hash router, theme switcher, sidebar & view orchestration.
// Uses classic scripts only so it works offline via file:// with zero server/network.
(function () {
  const esc = (s) =>
    String(s ?? '')
      .replaceAll('&', '&amp;')
      .replaceAll('<', '&lt;')
      .replaceAll('>', '&gt;')
      .replaceAll('"', '&quot;');
  const icon = (n, cls = 'ico') => globalThis.WORKSTATION_ICONS.svg(n, cls);

  const FLOW_ORDER = [
    'autonomy-loop',
    'arch-layers',
    'workspace-strategy',
    'pool-strategy',
    'data-lifecycle',
    'context-handoff',
    'mobile-verify',
    'gitlab-delivery',
    'remote-sync-fence',
    'remote-security-defense',
    'tern-ui-topology',
  ];
  const flowsById = {};
  for (const f of globalThis.WORKSTATION_FLOWS) flowsById[f.id] = f;
  const sortedFlows = FLOW_ORDER.map((id) => flowsById[id]).filter(Boolean);

  const mocks = globalThis.WORKSTATION_MOCKUPS;
  const mocksById = {};
  for (const m of mocks) mocksById[m.id] = m;

  const els = {
    sidebar: document.getElementById('dlSidebar'),
    main: document.getElementById('dlMain'),
    headerTitle: document.getElementById('dlHeaderTitle'),
    headerLead: document.getElementById('dlHeaderLead'),
    headerBadges: document.getElementById('dlHeaderBadges'),
    headerActions: document.getElementById('dlHeaderActions'),
    viewOverview: document.getElementById('view-overview'),
    viewFlow: document.getElementById('view-flow'),
    viewMock: document.getElementById('view-mock'),
    viewRoadmap: document.getElementById('view-roadmap'),
    viewGuide: document.getElementById('view-guide'),
    themeBtn: document.querySelector('[data-top="theme"]'),
    exportBtn: document.querySelector('[data-top="export"]'),
  };

  const state = {
    route: 'overview',
    param: '',
    params: {},
    theme: 'light',
  };

  // Theme initialization (URL ?theme=dark/light wins, then localStorage, then default light)
  function initTheme() {
    const q = new URLSearchParams(location.search).get('theme');
    let saved = null;
    try {
      saved = localStorage.getItem('workstation-design-theme');
    } catch {}
    const t = q === 'dark' || q === 'light' ? q : saved === 'dark' ? 'dark' : 'light';
    setTheme(t, false);
  }

  function setTheme(t, persist = true) {
    state.theme = t === 'dark' ? 'dark' : 'light';
    document.documentElement.setAttribute('data-theme', state.theme);
    if (els.themeBtn) {
      els.themeBtn.innerHTML = icon(state.theme === 'dark' ? 'sun' : 'moon');
    }
    if (persist) {
      try {
        localStorage.setItem('workstation-design-theme', state.theme);
      } catch {}
    }
  }

  // Controllers (created lazily once their DOM exists)
  const flowViewer = new globalThis.WORKSTATION_FlowViewer({
    viewport: document.getElementById('dlFlowViewport'),
    zoomLabel: document.getElementById('dlZoomLabel'),
    onSelect: (node, meta) => renderFlowInspector(node, meta),
  });

  document.getElementById('dlZoomOutBtn').addEventListener('click', () => flowViewer.zoomBy(1 / 1.2));
  document.getElementById('dlZoomInBtn').addEventListener('click', () => flowViewer.zoomBy(1.2));
  document.getElementById('dlFitBtn').addEventListener('click', () => flowViewer.fit());
  document.getElementById('dlReadFitBtn').addEventListener('click', () => flowViewer.fitReadable());
  document.getElementById('dlToggleInspBtn').addEventListener('click', () => {
    const insp = document.getElementById('dlFlowInspector');
    insp.hidden = !insp.hidden;
    if (!flowViewer._userZoomed) flowViewer.fit();
  });

  const mockHost = new globalThis.WORKSTATION_MockHost({
    toolbarEl: document.getElementById('dlMockToolbarMount'),
    stageScroll: document.getElementById('dlMockScroll'),
    notesEl: document.getElementById('dlMockNotes'),
    onNavigate: (id, params) => {
      const qs = params && Object.keys(params).length ? '?' + new URLSearchParams(params).toString() : '';
      location.hash = `#/mock/${id}${qs}`;
    },
  });

  const roadmapView = new globalThis.WORKSTATION_RoadmapView({
    scrollEl: document.getElementById('dlRoadScroll'),
  });

  function parseHash() {
    let h = location.hash || '#/overview';
    if (h.startsWith('#/')) h = h.slice(2);
    else if (h.startsWith('#')) h = h.slice(1);
    const qIdx = h.indexOf('?');
    const pathPart = qIdx === -1 ? h : h.slice(0, qIdx);
    const query = new URLSearchParams(qIdx === -1 ? '' : h.slice(qIdx + 1));
    const params = {};
    for (const [k, v] of query.entries()) params[k] = v;
    const segs = pathPart.split('/').filter(Boolean);
    const route = segs[0] || 'overview';
    let param = segs[1] || '';
    if (route === 'mock' && segs[2] && !params.tab) params.tab = segs[2];
    if (route === 'flow' && segs[2] && !params.scenario) params.scenario = segs[2];
    return { route, param, params };
  }

  function navigate(hash) {
    if (location.hash === hash) handleRoute();
    else location.hash = hash;
  }

  function showOnlyView(key) {
    const map = {
      overview: els.viewOverview,
      flow: els.viewFlow,
      mock: els.viewMock,
      roadmap: els.viewRoadmap,
      guide: els.viewGuide,
    };
    for (const [k, el] of Object.entries(map)) {
      el.hidden = k !== key;
    }
  }

  function renderSidebar() {
    const isCurrent = (r, p) => state.route === r && (p === undefined || state.param === p);
    const item = (href, title, meta, iconName, active) =>
      `<button type="button" class="dl-nav-item" aria-current="${active ? 'page' : 'false'}" data-nav-href="${esc(href)}">${icon(iconName)}<span class="dl-nav-text">${esc(title)}${meta ? `<span class="dl-nav-meta">${esc(meta)}</span>` : ''}</span></button>`;

    const flowItems = sortedFlows
      .map((f) => item(`#/flow/${f.id}`, f.shortTitle, '', 'route', isCurrent('flow', f.id)))
      .join('');
    const mockItems = mocks
      .map((m) => item(`#/mock/${m.id}`, m.shortTitle, '', 'layers', isCurrent('mock', m.id)))
      .join('');

    els.sidebar.innerHTML = `
      <div class="dl-nav-group">
        <div class="dl-nav-group-title">导览与规范</div>
        ${item('#/overview', '设计导览', '从这里开始', 'layers', state.route === 'overview')}
        ${item('#/guide', '设计规范与代码映射', '12 条禁令与文件对应', 'shield-check', state.route === 'guide')}
      </div>
      <div class="dl-nav-group">
        <div class="dl-nav-group-title"><span>流程图</span><span>${sortedFlows.length} 张</span></div>
        ${flowItems}
      </div>
      <div class="dl-nav-group">
        <div class="dl-nav-group-title"><span>界面设计稿</span><span>${mocks.length} 张</span></div>
        ${mockItems}
      </div>
      <div class="dl-nav-group">
        <div class="dl-nav-group-title">真实 Backlog 数据</div>
        ${item('#/roadmap', 'M0–M5 任务与波次', `${globalThis.WORKSTATION_PLAN_DATA.totals.tasks} 任务 · ${globalThis.WORKSTATION_PLAN_DATA.totals.globalCriticalWu} WU 关键路径`, 'activity', state.route === 'roadmap')}
      </div>`;
  }

  function updateTopTabs() {
    const setTxt = (id, txt) => { const el = document.getElementById(id); if (el) el.textContent = String(txt); };
    setTxt('dlFlowCountPill', sortedFlows.length);
    setTxt('dlMockCountPill', mocks.length);
    setTxt('dlPlanCountPill', globalThis.WORKSTATION_PLAN_DATA.totals.tasks);
    const tabs = Array.from(document.querySelectorAll('.dl-mode-tab'));
    let anyActive = false;
    tabs.forEach((b) => {
      const m = b.getAttribute('data-mode');
      const active =
        (m === 'flow' && (state.route === 'flow' || state.route === 'overview')) ||
        (m === 'mock' && state.route === 'mock') ||
        (m === 'roadmap' && state.route === 'roadmap');
      if (active) anyActive = true;
      b.setAttribute('aria-selected', active ? 'true' : 'false');
      b.setAttribute('tabindex', active ? '0' : '-1');
    });
    if (!anyActive && tabs[0]) {
      tabs[0].setAttribute('tabindex', '0');
    }
    if (els.exportBtn) els.exportBtn.hidden = state.route !== 'flow';
  }

  function setHeader(title, lead, badges = [], actionsHtml = '') {
    els.headerTitle.textContent = title;
    els.headerLead.textContent = lead || '';
    els.headerLead.hidden = !lead;
    els.headerBadges.innerHTML = badges.map((b) => globalThis.WORKSTATION_MK.badge(b, 'neutral')).join('');
    els.headerBadges.hidden = !badges.length;
    els.headerActions.innerHTML = actionsHtml;
    els.headerActions.hidden = !actionsHtml;
  }

  // ---------------- Inspector for flowcharts ----------------
  function renderFlowInspector(node, meta) {
    const el = document.getElementById('dlFlowInspector');
    if (!el) return;
    const f = flowViewer.flow;
    if (!f) return;
    if (!node) {
      const scenariosHtml = (f.scenarios || []).length
        ? `<div class="dl-insp-section"><div class="dl-insp-h">流程演示脚本（可自动播放 / 手动步进）</div><div style="display:flex;flex-direction:column;gap:6px">${f.scenarios
            .map(
              (sc, i) =>
                `<button type="button" class="sf-button" data-size="sm" data-variant="${i === 0 ? 'tint' : ''}" data-flow-play="${esc(sc.id)}"><span class="sf-btn-label">${icon('play', 'ico sm')} ${esc(sc.title)}</span></button>`
            )
            .join('')}</div></div>`
        : '';
      el.innerHTML = `
        <div class="dl-insp-section">
          <div class="mk-muted" style="font-size:11.5px">图纸说明</div>
          <div class="dl-insp-title">${esc(f.shortTitle)}</div>
          <p class="dl-insp-p">${esc(f.lead)}</p>
        </div>
        ${scenariosHtml}
        <div class="dl-insp-section">
          <div class="dl-insp-h">节点与连线颜色语义</div>
          <div class="dl-chip-wrap" style="flex-direction:column;align-items:flex-start;gap:7px">
            <div class="dl-legend-item"><span class="dl-legend-swatch" style="background:var(--accent-tint);box-shadow:inset 0 0 0 1px var(--accent)"></span>蓝：主流程模块 / 核心执行路径</div>
            <div class="dl-legend-item"><span class="dl-legend-swatch" style="background:var(--ok-tint);box-shadow:inset 0 0 0 1px var(--ok)"></span>绿：通过、成功终态、安全到达</div>
            <div class="dl-legend-item"><span class="dl-legend-swatch" style="background:var(--warn-tint);box-shadow:inset 0 0 0 1px var(--warn)"></span>黄：判断分支、护栏、待审批 Gate</div>
            <div class="dl-legend-item"><span class="dl-legend-swatch" style="background:var(--bad-tint);box-shadow:inset 0 0 0 1px var(--bad)"></span>红：隔离、拒绝、冲突与危险阻断</div>
            <div class="dl-legend-item"><span class="dl-legend-swatch" style="background:var(--live-tint);box-shadow:inset 0 0 0 1px var(--live)"></span>紫：运行中的工作 / 底层渲染引擎</div>
          </div>
        </div>
        <div class="dl-insp-section">
          <p class="dl-insp-p">点击任意节点查看职责、输入输出、不变量与对应的真实 Backlog 任务 ID；点击连线旁的标签旁的空白可取消高亮。滚轮缩放、拖拽平移。</p>
        </div>`;
      return;
    }

    const taskChips = (node.tasks || []).length
      ? node.tasks.map((t) => `<button type="button" class="dl-task-chip" data-goto-task="${esc(t)}" title="在实施路线中查看此任务">${esc(t)}</button>`).join('')
      : '<span class="mk-muted" style="font-size:12px">架构基础设施（外部系统或官方组件）</span>';
    el.innerHTML = `
      <div class="dl-insp-section">
        <div class="mk-chip-wrap">${globalThis.WORKSTATION_MK.badge(node.kind === 'decision' ? '判断分支' : node.kind === 'gate' ? '审批 Gate' : node.kind === 'store' ? '持久化账本' : node.kind === 'terminal' ? '状态终态' : node.kind === 'external' ? '外部系统' : '模块节点', node.tone === 'ok' ? 'success' : node.tone === 'warn' ? 'warning' : node.tone === 'bad' ? 'error' : 'accent')}<button type="button" class="sf-button" data-size="sm" data-variant="quiet" data-flow-clear style="margin-left:auto"><span class="sf-btn-label">取消选中</span></button></div>
        <div class="dl-insp-title">${esc(node.title)}</div>
        ${node.sub ? `<div class="dl-insp-sub">${esc(node.sub)}</div>` : ''}
      </div>
      <div class="dl-insp-section">
        <div class="dl-insp-h">职责与边界</div>
        <p class="dl-insp-p">${esc(node.desc || '')}</p>
      </div>
      ${node.inputs || node.outputs ? `<div class="dl-insp-section"><div class="dl-insp-h">Interface（输入 / 输出）</div><div class="dl-io-row"><span class="dl-io-k">输入</span><span class="dl-io-v">${esc(node.inputs || '—')}</span></div><div class="dl-io-row"><span class="dl-io-k">输出</span><span class="dl-io-v">${esc(node.outputs || '—')}</span></div></div>` : ''}
      ${(node.invariants || []).length ? `<div class="dl-insp-section"><div class="dl-insp-h">必须守住的不变量 / 红线</div><ul class="dl-insp-list">${node.invariants.map((i) => `<li>${esc(i)}</li>`).join('')}</ul></div>` : ''}
      <div class="dl-insp-section">
        <div class="dl-insp-h">对应 Backlog 任务（点击查看依赖与文件）</div>
        <div class="dl-chip-wrap">${taskChips}</div>
        ${node.ref ? `<div class="dl-insp-sub" style="margin-top:8px">契约 / 架构索引：${esc(node.ref)}</div>` : ''}
      </div>`;
  }

  // ---------------- Overview & Guide ----------------
  function renderOverview() {
    const P = globalThis.WORKSTATION_PLAN_DATA;
    const statItems = globalThis.WORKSTATION_MK.stats([
      { label: '细化实施任务', value: String(P.totals.tasks), sub: `共 ${P.totals.wu} WU · S:${P.totals.sizes.S} M:${P.totals.sizes.M} L:${P.totals.sizes.L}` },
      { label: '全局关键路径', value: `${P.totals.globalCriticalWu} WU`, sub: `${P.totals.globalCriticalTaskCount} 个任务决定最短墙钟` },
      { label: '本册流程图规模', value: `${globalThis.WORKSTATION_FLOWS.reduce((a, f) => a + f.nodes.length, 0)} 节点`, sub: `${globalThis.WORKSTATION_FLOWS.length} 张图 · 连线零穿框机器校验` },
      { label: '桌面 UI 运行时', value: '0 Electron', sub: 'Tern stencil-ui + Metal 原生像素' },
    ]);

    els.viewOverview.innerHTML = `
      <div class="sf-region sf-sans" style="padding:22px 24px 36px;max-width:1320px;margin:0 auto;display:flex;flex-direction:column;gap:24px">
        <div style="display:grid;grid-template-columns:minmax(0,1.35fr) minmax(0,1fr);gap:28px;align-items:start" class="ov-hero">
          <div>
            <div class="mk-muted" style="font-size:12px;margin-bottom:8px">个人 AI 开发工作台 · 流程与原生界面设计册（离线 HTML · 基于真实架构与任务契约）</div>
            <h2 style="margin:0;font-size:26px;line-height:34px;font-weight:650;letter-spacing:-0.03em;color:var(--t1);max-width:22ch">发一句话任务，自我闭环到 Draft MR + CI 绿。</h2>
            <p style="margin:10px 0 16px;font-size:14px;line-height:22px;color:var(--t2);max-width:60ch">界面直接用 Tern 这套 Rust UI 框架画像素，主 harness 是 omp，跨 harness 共享同一份上下文账本；移动验证只碰自建模拟器，默认交付到 GitLab Draft MR + CI 绿后停下交给你合并。</p>
            <div class="mk-composer" style="max-width:640px;padding:10px 12px">
              <div style="display:flex;align-items:center;gap:8px;font-size:12px;color:var(--t3)"><span class="mk-tabular">$ ws task run</span><span class="mk-badge-soft accent">交互体验</span></div>
              <textarea data-ov-cmd aria-label="输入任务指令以推演自主闭环流程" style="min-height:44px;font-size:14px">给 Feed 列表加下拉刷新与骨架屏，在 iOS 和 Android 模拟器验证通过，最后提 Draft MR 跟到 CI 绿</textarea>
              <div class="mk-composer-bar">
                <span class="mk-muted" style="font-size:11.5px">点击下方按钮，立即在自主闭环流程图上逐步播放系统如何执行</span>
                <span style="flex:1"></span>
                <button type="button" class="sf-button" data-size="sm" data-variant="primary" data-ov-play>${icon('play', 'ico sm')}<span class="sf-btn-label">推演这条任务</span></button>
              </div>
            </div>
          </div>
          <div style="border-top:1px solid var(--l2);border-bottom:1px solid var(--l2);padding:4px 0">
            <div style="display:flex;gap:10px;padding:11px 0;border-bottom:1px solid var(--l1)"><span style="color:var(--accent-ink)">${icon('layers')}</span><div><div style="font-weight:600;font-size:13px">原版 Tern 原生界面 · 不用 Electron</div><div class="mk-muted" style="font-size:12px;margin-top:2px;line-height:17px">stencil-ui + stencil-gfx（Metal）画像素；ACP 聊天用官方 tern-acpchat，omp 直接用原生 TSP，Mission Control 用 ui.luau。</div></div></div>
            <div style="display:flex;gap:10px;padding:11px 0;border-bottom:1px solid var(--l1)"><span style="color:var(--accent-ink)">${icon('git-branch')}</span><div><div style="font-weight:600;font-size:13px">omp 主力 + ACP 多 harness · 上下文共享</div><div class="mk-muted" style="font-size:12px;margin-top:2px;line-height:17px">写者租约单写者唯一，Capsule 按 token 预算选块并绑 treeHash，崩溃后按 Prompt Marker 先查后重发。</div></div></div>
            <div style="display:flex;gap:10px;padding:11px 0"><span style="color:var(--accent-ink)">${icon('shield-check')}</span><div><div style="font-weight:600;font-size:13px">模拟器验证 + GitLab 交付有边界</div><div class="mk-muted" style="font-size:12px;margin-top:2px;line-height:17px">ownedByWorkstation 双条件保护自有模拟器，证据绑 treeHash；CI 自修 ≤3 轮，不自动 merge。</div></div></div>
          </div>
        </div>

        ${statItems}

        <div>
          <div style="font-size:15px;font-weight:600;margin-bottom:10px">快速进入核心图纸与设计稿</div>
          <div style="display:grid;grid-template-columns:repeat(auto-fit,minmax(320px,1fr));gap:14px">
            <div class="mk-flat-list">
              <div class="mk-sb-sec" style="padding:8px 12px"><span>流程图（点击即看 · 可播放）</span></div>
              ${['autonomy-loop', 'workspace-strategy', 'pool-strategy', 'context-handoff', 'mobile-verify'].map((id) => flowsById[id]).filter(Boolean).map((f) => `<button type="button" class="mk-flat-row" data-nav-href="#/flow/${f.id}">${icon('route', 'ico sm mk-muted')}<span style="flex:1"><span style="display:block;font-weight:550;color:var(--t1);font-size:13px">${esc(f.shortTitle)}</span><span class="mk-muted" style="font-size:11.5px">${esc(f.badge)} · ${f.nodes.length} 个节点</span></span>${icon('chevron-right', 'ico sm mk-muted')}</button>`).join('')}
            </div>
            <div class="mk-flat-list">
              <div class="mk-sb-sec" style="padding:8px 12px"><span>高保真界面设计稿（可操作）</span></div>
              ${['tern-desktop', 'pool-dashboard', 'tsp-cockpit'].map((id) => mocksById[id]).filter(Boolean).map((m) => `<button type="button" class="mk-flat-row" data-nav-href="#/mock/${m.id}">${icon('layers', 'ico sm mk-muted')}<span style="flex:1"><span style="display:block;font-weight:550;color:var(--t1);font-size:13px">${esc(m.shortTitle)}</span><span class="mk-muted" style="font-size:11.5px">${esc(m.badge)}</span></span>${icon('chevron-right', 'ico sm mk-muted')}</button>`).join('')}
            </div>
            <div class="mk-flat-list">
              <div class="mk-sb-sec" style="padding:8px 12px"><span>真实数据与契约映射</span></div>
              <button type="button" class="mk-flat-row" data-nav-href="#/roadmap">${icon('activity', 'ico sm mk-muted')}<span style="flex:1"><span style="display:block;font-weight:550;color:var(--t1);font-size:13px">M0–M5 任务与波次矩阵</span><span class="mk-muted" style="font-size:11.5px">${globalThis.WORKSTATION_PLAN_DATA.totals.tasks} 任务真实数据 · 可点击检索</span></span>${icon('chevron-right', 'ico sm mk-muted')}</button>
              <button type="button" class="mk-flat-row" data-nav-href="#/guide">${icon('shield-check', 'ico sm mk-muted')}<span style="flex:1"><span style="display:block;font-weight:550;color:var(--t1);font-size:13px">设计规范与代码文件映射</span><span class="mk-muted" style="font-size:11.5px">设计稿对应哪些 Luau/TS 模块与任务卡</span></span>${icon('chevron-right', 'ico sm mk-muted')}</button>
            </div>
          </div>
        </div>
      </div>`;
  }

  function renderGuide() {
    const M = globalThis.WORKSTATION_MK;
    const mockMapRows = [
      ['Tern 桌面工作台（聊天 + Mission Control 5 Tab）', 'clients/tern-plugin/ui.luau · views/overview.luau · views/detail.luau · views/gates.luau · views/evidence.luau · mr/views-mr.luau；Facade 侧 acp-facade', 'M2-PLG-01 / 02 / 04 · M4-VWR-02 · M4-DMN-01 · M2-FAC-03 / 04'],
      ['原生 Diff Review + AI 批注', 'clients/tern-plugin/window/annotate.luau · window.luau（cx.git:annotate + annotation click）· packages/forge-gitlab/src/discussions.ts', 'M2-PLG-03 / 05 · M4-GLB-04 · M4-VWR-03'],
      ['TSP 全屏工作流驾驶舱 / 原生 Mission Control', 'packages/tsp-panes/src/{mission-pane.tsx,runtime.ts}：官方 `@stencil-hq/tern`（1.0.6）TSX TSP SDK → surface.render 原生组件树；TSP-03 经 `workstation pane open` 或 Luau `open-cockpit` 拉起', 'M2-TSP-01 · M2-TSP-02 · M2-TSP-03 · M2-PLG-05（window.luau 接线）'],
      ['多仓 WorkspaceSet 与 ChangeSet 跨仓交付（桌面稿可切「多仓工程」查看）', 'packages/workspace/src/multi/{repo-inventory,worktree-adapter,reflink-adapter,provider-router,composite-tree}.ts · packages/workflow/src/multi/* · packages/forge-gitlab/src/changeset-linker.ts', 'M0-CON-05 · M0-WSM-02 / 03 · M3-WSM-01 · M4-CHS-01'],
      ['数据生命周期 / GC / 冷归档 / 快照恢复（流程图 data-lifecycle）', 'packages/storage/src/{event-store,outbox,receipts}.ts · packages/storage/src/lifecycle/{retention,watermarks,backup,restore-verify}.ts · packages/artifacts/src/{cas,links,gc,spool}.ts', 'M0-STO-01 · M0-STO-02 · M0-ART-01 · M1-DLC-01 · M1-LPB-01'],
      ['目录池与并行互斥控制台（FutuClient1..N 多目录池）', 'packages/workspace/src/pool/{directory-pool-broker,lease-coordinator,host-lock,slot-snapshot-backup,slot-restore,ftc-adapter,script-bootstrap}.ts · packages/contracts/src/{pool,control/pool}.ts · apps/workstationd/src/routes/pool.ts · apps/workstation/src/commands/pool.ts', 'M0-CON-06 · M0-LPB-01 · M1-LPB-01 · M1-LPB-02 · M3-LPB-01'],
      ['远程 Web 审批（手机 + 桌面）', 'clients/web/src/views/{gates,tasks,task-detail,new-task}.js · reducer.js · api.js；服务端 packages/web-remote/src/server.ts', 'M5-WUI-01 · M5-WAP-01 · M5-SEC-02 · M5-DMN-01'],
      ['omp 原生 TSP 会话与 rewind', 'omp 自带 TSP（role:"omp.session" / omp.rewind）由 tern-surface 渲染；Core 只读观测用 omp-jsonl-tail.ts', 'M0-OMP-02 / 03 · M1-CTX-08'],
    ];
    const bans = [
      ['1. 文本按钮不套 999px 胶囊', '所有按钮使用 Tern `.sf-button`（6px 圆角、--fill-2 墨水洗底）；仅徽章 `.sf-badge` 与官方 carve-out 的 omp model selector pill 用胶囊。'],
      ['2. 圆角容器禁左侧色条', '全部卡片、Gate、批注、提示条一律靠状态点、徽章、图标或浅底色表达状态，零 `border-left` 色条。'],
      ['3. 不用像素位移硬凑居中', '按钮与行使用 flex align-items:center / grid 对齐，无 `margin-top:-1px` 类 hack。'],
      ['4. 优先矢量图标，不拿 emoji 当图标', '内置 60+ 个纯 SVG 24×24 描边线性图标（`icons.js`），零 emoji 图标。'],
      ['5. 零重复与死 chrome', '状态只在一处表达；已解决的 Gate 收起操作按钮只留幂等验证；不画多余统计横幅。'],
      ['6. 一个容器一层表面（禁 card-in-card）', '表格直接铺在页面 main 上；批注用全宽 hairline 分隔条（`.mk-anno`）而不是卡片里塞卡片。'],
      ['7. 无 AI 渐变光晕 / slate 深蓝黑', '暗色背景严格用 Tern `--bg-1 #070709` → `--bg-4 #17171a` 中性炭灰阶梯，无彩色辉光。'],
      ['8. UI 不用 monospace', '标签、标题、分支、SHA/treeHash、计数全部 Geist（数字 tabular-nums）；mono（Ioskeley Mono Term）只给代码、diff 和终端输出。'],
      ['9. 不用居中 dim 弹窗抢焦点', '审批用聊天内嵌 ask 卡、Gates 内联按钮与手机内联二次确认条，全程零居中 modal。'],
      ['10. 不裸 dump JSON / 不泄露内部 ID', '事件与参数全部语义化渲染（徽章、KV、摘要）；event 数据展示为类型化字段。'],
      ['11. 动效响应操作、克制时长', '流程图播放与状态高亮是用户触发或用于说明顺序的动效；尊重 prefers-reduced-motion。'],
      ['12. 状态诚实（不为了截图好看造假）', '四态切换展示 stale 证据 dim、403 POLICY_DENIED 拒绝态、GATE 幂等与 STALE_GENERATION 拒绝逻辑，均来自契约真实规则。'],
    ];

    els.viewGuide.innerHTML = `<div class="dl-road-inner sf-region sf-sans" style="max-width:1240px;padding:6px 0 30px">
      ${M.card({
        title: '离线打开方式与文件结构',
        icon: 'folder',
        body: `<div class="mk-prose" style="font-size:13px">
          <p>直接用浏览器（Chrome / Edge / Safari 新版）打开本文件即可：<code>docs/design/index.html</code>。所有脚本都是 classic script、所有样式与字体都在本地 <code>assets/</code> 下，<strong>零 fetch、零 ES Module 跨域限制、零外网 CDN</strong>，双击（file://）或任意静态服务器都能跑。</p>
          <p>我们直接复制并原样加载了 Tern 仓库（MIT 许可）的样式表（<code>assets/tern-css/theme.css</code>、<code>sf-surface.css</code>、<code>sf-omp-tools.css</code> 等）与 OFL 开源字体（Geist、Ioskeley Mono Term），并附带 <code>assets/licenses/</code> 许可文本。因此设计稿里的按钮、徽章、表格、卡片、工具卡就是 Tern 原生 UI 样式表本身的渲染结果。</p>
          <p>若更新了 <code>plan/tasks/*.json</code>，在仓库根运行 <code>node scripts/design/build-plan-data.mjs</code> 重新生成路线图数据；运行 <code>node scripts/design/validate-design.mjs</code> 可校验流程图零节点重叠、零连线穿框、零标签碰撞以及引用的任务 ID 全部真实存在。</p>
        </div>`,
      })}
      ${M.card({
        title: '每张界面设计稿 ↔ 落地文件 ↔ 任务卡映射',
        icon: 'layers',
        body: M.table({
          widths: ['230px', '1.7fr', '1.1fr'],
          headers: ['设计稿', '对应代码模块与文件', '负责落地的任务卡'],
          rows: mockMapRows,
        }),
      })}
      ${M.card({
        title: '遵循 Tern design-rulebook 12 条硬禁令的自检表',
        icon: 'shield-check',
        body: M.table({
          widths: ['240px', '1fr'],
          headers: ['规则', '本设计册中的落实方式'],
          rows: bans,
        }),
      })}
      ${M.card({
        title: 'UI 技术栈选型速记（与架构决策一致）',
        icon: 'cpu',
        body: `<div class="mk-prose" style="font-size:13px">
          <p><strong>桌面主界面</strong>：原版 Tern 窗口外壳 + 四条原生通道（omp 原生 TSP pane、ACP → tern-acpchat、Luau ui.luau 伴随小组件/批注、以及官方 <code>@stencil-hq/tern</code> 1.0.6 TSX TSP SDK 写的重型 TSX 原生面板）。像素全部由 Tern Rust UI 框架绘制，不用 Electron、M0–M5 默认不改 Tern Rust。详见 <code>docs/architecture/workspace-and-tern-native-ui.md</code>。</p>
          <p><strong>TSX 原生面板代码形态预览</strong>（设计稿中的组件树映射成 TSX 后直接喂给 Tern 渲染）：</p>
          <div class="mk-codebox">import { connect } from '@stencil-hq/tern';
const session = await connect({ app: 'workstation-mission' });
if (session) {
  const surface = session.open({ mode: 'screen', font: 'sans', title: 'Mission Control', closable: true });
  surface.render(&lt;col&gt;
    &lt;stats items={[{ label: '进行中', value: '3' }, { label: '待审批', value: '2', tone: 'warning' }]} /&gt;
    &lt;table selectable onSelect={(e) =&gt; selectTask(e.item)} columns={cols} rows={rows} /&gt;
  &lt;/col&gt;);
}</div>
          <p><strong>多仓工程工作区</strong>：单仓用 git worktree；多仓在统一任务根下按原 <code>relPath</code> 每仓各建 worktree（保证相对路径引用指向隔离副本），不能用 worktree 的仓用 APFS CoW 快照（<code>cp -Rc</code>），交付用 <code>ChangeSet</code> 管理多仓分支、多 Draft MR 互相链接与按各 MR 精确 headSha 聚合 CI（绝不自动 merge）。桌面设计稿工具栏可切「单仓 / 多仓」直接看效果。</p>
          <p><strong>局部重 Web 需求</strong>：仅在 pane 内用 TSP <code>web</code> 节点或 <code>web.embed</code>（系统 WKWebView，非捆绑 Chromium）。<strong>远程浏览器/无 Tern 环境</strong>：clients/web 轻量页面。</p>
          <p><strong>为什么不直接拿 stencil-ui crate 写独立 Rust App</strong>：crate <code>publish=false</code> 无外部兼容承诺，且聊天/diff 批注/Agents 管理等成熟界面在 <code>app/tern</code> 与 <code>tern-acpchat</code> 而不在通用 <code>lib/ui</code> 里——自写会丢掉它们并拖慢上游合并。详见 <code>docs/architecture/ui-stack-and-tsp.md</code>。</p>
        </div>`,
      })}
    </div>`;
  }

  // ---------------- Route handler ----------------
  function handleRoute() {
    flowViewer.stopPlayback();
    const r = parseHash();
    state.route = r.route;
    state.param = r.param;
    state.params = r.params;

    renderSidebar();
    updateTopTabs();
    els.main.scrollTop = 0;

    if (r.route === 'overview') {
      setHeader('设计导览：流程图集与高保真原生界面设计稿', '本册把 Workstation 的核心运行机制画成可交互、可播放的流程图，并用 Tern 原生 CSS 把关键界面设计稿做成了能点能操作的 HTML 原型。', [`${sortedFlows.length} 张流程图`, `${mocks.length} 张交互设计稿`, `${globalThis.WORKSTATION_PLAN_DATA.totals.tasks} 任务真实数据`]);
      showOnlyView('overview');
      renderOverview();
      return;
    }
    if (r.route === 'guide') {
      setHeader('设计规范与代码映射', '设计令牌、原生 CSS 来源、12 条设计硬禁令遵守情况，以及每张设计稿对应的具体代码文件和 Backlog 任务卡。', ['Tern MIT 样式原样复用', 'OFL 字体离线打包']);
      showOnlyView('guide');
      renderGuide();
      return;
    }
    if (r.route === 'roadmap') {
      const P = globalThis.WORKSTATION_PLAN_DATA;
      setHeader('M0–M5 实施路线与真实 Backlog 波次矩阵', `由 scripts/design/build-plan-data.mjs 直接从 plan/meta.json 与 plan/tasks/*.json 生成：共 ${P.totals.tasks} 个任务、${P.totals.wu} WU，全局关键路径 ${P.totals.globalCriticalWu} WU。点击任意任务格或关键链节点可查看依赖与文件所有权。`, ['数据与计划源同步', '0 无序文件冲突']);
      showOnlyView('roadmap');
      roadmapView.mount(r.params);
      return;
    }
    if (r.route === 'flow') {
      const flow = flowsById[r.param] || sortedFlows[0];
      if (!flow) return;
      state.param = flow.id;
      const actionsHtml = flow.scenarios && flow.scenarios.length
        ? `<select class="dl-select" id="dlScenarioSelect" aria-label="选择演示场景">${flow.scenarios.map((sc) => `<option value="${esc(sc.id)}"${r.params.scenario === sc.id ? ' selected' : ''}>${esc(sc.title)}</option>`).join('')}</select><button type="button" class="sf-button" data-size="sm" data-variant="primary" id="dlPlayBtn">${icon('play', 'ico sm')}<span class="sf-btn-label">播放流程</span></button>`
        : '';
      setHeader(flow.title, flow.lead, flow.badges || [], actionsHtml);
      showOnlyView('flow');
      renderFlowInspector(null);
      // Ensure size non-zero before load/fit
      requestAnimationFrame(() => {
        flowViewer.loadFlow(flow);
        flowViewer.fit();
        if (r.params.scenario || r.params.autoplay === '1') {
          flowViewer.startScenario(r.params.scenario || flow.scenarios?.[0]?.id, { autoStart: true });
        }
        const btn = document.getElementById('dlPlayBtn');
        if (btn) {
          btn.onclick = () => {
            const sel = document.getElementById('dlScenarioSelect');
            flowViewer.startScenario(sel ? sel.value : undefined);
          };
        }
      });
      return;
    }
    if (r.route === 'mock') {
      const def = mocksById[r.param] || mocks[0];
      state.param = def.id;
      setHeader(def.title, def.lead, def.badges || []);
      showOnlyView('mock');
      mockHost.mount(def, r.params);
      requestAnimationFrame(() => mockHost.applyZoom());
      return;
    }
    navigate('#/overview');
  }

  // ---------------- Global event wiring ----------------
  const skipLink = document.querySelector('.dl-skip-link');
  if (skipLink && els.main) {
    skipLink.addEventListener('click', (e) => {
      e.preventDefault();
      els.main.focus();
    });
  }

  const modeTablist = document.querySelector('.dl-mode-tabs');
  if (modeTablist) {
    modeTablist.addEventListener('keydown', (e) => {
      const tab = e.target.closest('.dl-mode-tab');
      if (!tab) return;
      const tabs = Array.from(modeTablist.querySelectorAll('.dl-mode-tab'));
      const idx = tabs.indexOf(tab);
      if (idx === -1) return;
      let nextIdx = -1;
      if (e.key === 'ArrowRight') nextIdx = (idx + 1) % tabs.length;
      else if (e.key === 'ArrowLeft') nextIdx = (idx - 1 + tabs.length) % tabs.length;
      else if (e.key === 'Home') nextIdx = 0;
      else if (e.key === 'End') nextIdx = tabs.length - 1;
      if (nextIdx !== -1) {
        e.preventDefault();
        tabs[nextIdx].focus();
        tabs[nextIdx].click();
      }
    });
  }

  document.addEventListener('click', (e) => {
    const navBtn = e.target.closest('[data-nav-href]');
    if (navBtn) {
      navigate(navBtn.getAttribute('data-nav-href'));
      return;
    }
    const modeBtn = e.target.closest('.dl-mode-tab');
    if (modeBtn) {
      const m = modeBtn.getAttribute('data-mode');
      if (m === 'flow') navigate('#/flow/autonomy-loop');
      else if (m === 'mock') navigate('#/mock/tern-desktop');
      else if (m === 'roadmap') navigate('#/roadmap');
      return;
    }
    const flowPlayBtn = e.target.closest('[data-flow-play]');
    if (flowPlayBtn) {
      flowViewer.startScenario(flowPlayBtn.getAttribute('data-flow-play'));
      return;
    }
    if (e.target.closest('[data-flow-clear]')) {
      flowViewer.selectNode(null);
      return;
    }
    const taskChip = e.target.closest('[data-goto-task]');
    if (taskChip) {
      navigate(`#/roadmap?task=${encodeURIComponent(taskChip.getAttribute('data-goto-task'))}`);
      return;
    }
    if (e.target.closest('[data-ov-play]')) {
      location.hash = '#/flow/autonomy-loop';
      setTimeout(() => {
        if (flowViewer.flow && flowViewer.flow.id === 'autonomy-loop') flowViewer.startScenario('happy');
      }, 120);
      return;
    }
    const topBtn = e.target.closest('[data-top]');
    if (topBtn) {
      const t = topBtn.getAttribute('data-top');
      if (t === 'theme') setTheme(state.theme === 'dark' ? 'light' : 'dark');
      else if (t === 'export' && flowViewer.flow) flowViewer.exportSvg();
      else if (t === 'guide') navigate('#/guide');
      else if (t === 'pop') window.open(location.href, '_blank', 'noopener');
    }
  });

  window.addEventListener('hashchange', handleRoute);

  // Keyboard shortcuts for flow viewer (non-input focus)
  window.addEventListener('keydown', (e) => {
    if (e.target.matches('input, textarea, select')) return;
    if (state.route === 'flow') {
      if (e.key === '+' || e.key === '=') flowViewer.zoomBy(1.15);
      else if (e.key === '-') flowViewer.zoomBy(1 / 1.15);
      else if (e.key === '0' || e.key === 'f') flowViewer.fit();
      else if (e.key === 'Escape') {
        flowViewer.stopPlayback();
        flowViewer.selectNode(null);
      }
    }
  });

  initTheme();
  handleRoute();

  // Public API for automated verification & embedding
  globalThis.WORKSTATION_DESIGN_APP = {
    navigate,
    setTheme,
    parseHash,
    getState: () => ({ ...state, currentFlow: flowViewer.flow?.id, selectedNode: flowViewer.selectedNodeId }),
    flowViewer,
    mockHost,
    roadmapView,
    playFlow: (flowId, scenarioId) => {
      navigate(`#/flow/${flowId}`);
      setTimeout(() => flowViewer.startScenario(scenarioId), 80);
    },
  };
})();
