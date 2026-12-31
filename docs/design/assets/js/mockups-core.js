// Shared mockup builders (Tern native classes) + Tern Desktop and Native Diff mockups.
globalThis.WORKSTATION_MOCKUPS = globalThis.WORKSTATION_MOCKUPS || [];

(function (root) {
  const I = () => root.WORKSTATION_ICONS;
  function esc(s) {
    return String(s ?? '')
      .replaceAll('&', '&amp;')
      .replaceAll('<', '&lt;')
      .replaceAll('>', '&gt;')
      .replaceAll('"', '&quot;');
  }

  function badge(text, tone = 'neutral') {
    const t = ['accent', 'info', 'success', 'warning', 'error', 'pending', 'muted', 'neutral'].includes(tone) ? tone : 'neutral';
    return `<span class="sf-badge" data-tone="${t}">${esc(text)}</span>`;
  }
  function soft(text, cls = '') {
    return `<span class="mk-badge-soft ${cls}">${esc(text)}</span>`;
  }
  function btn(label, act, opts = {}) {
    const sz = opts.size || 'sm';
    const variant = opts.variant ? ` data-variant="${opts.variant}"` : '';
    const onCls = opts.on ? ' on' : '';
    const dis = opts.disabled ? ' disabled' : '';
    const extra = opts.extra || '';
    const icon = opts.icon ? I().svg(opts.icon, 'ico') : '';
    return `<button type="button" class="sf-button${onCls}" data-size="${sz}"${variant}${dis} data-act="${esc(act)}" ${extra}>${icon}<span class="sf-btn-label">${esc(label)}</span></button>`;
  }
  function iconBtn(icon, act, title = '', opts = {}) {
    const label = opts.ariaLabel || title || icon;
    return `<button type="button" class="dl-icon-btn" data-act="${esc(act)}" ${title ? `title="${esc(title)}"` : ''} aria-label="${esc(label)}" ${opts.extra || ''}>${I().svg(icon)}</button>`;
  }
  function tabs(items, activeId, act) {
    return `<div class="sf-tabs" role="tablist">${items
      .map(
        (it) =>
          `<button type="button" role="tab" aria-selected="${it.id === activeId}" class="sf-tab${it.id === activeId ? ' on' : ''}" data-act="${esc(act)}" data-id="${esc(it.id)}"><span>${esc(it.label)}</span>${it.count !== undefined ? `<span class="mk-muted">${esc(it.count)}</span>` : ''}</button>`
      )
      .join('')}</div>`;
  }
  function seg(items, activeId, act) {
    return `<div class="sf-tabs seg" role="tablist">${items
      .map(
        (it) =>
          `<button type="button" role="tab" aria-selected="${it.id === activeId}" class="sf-tab${it.id === activeId ? ' on' : ''}" data-act="${esc(act)}" data-id="${esc(it.id)}">${esc(it.label)}</button>`
      )
      .join('')}</div>`;
  }
  function stats(items) {
    return `<div class="sf-stats">${items
      .map(
        (s) =>
          `<div class="sf-stat"${s.tone ? ` data-tone="${esc(s.tone)}"` : ''}><div class="sf-stat-label">${esc(s.label)}</div><div class="sf-stat-value">${esc(s.value)}</div>${s.sub ? `<div class="sf-stat-sub">${esc(s.sub)}</div>` : ''}</div>`
      )
      .join('')}</div>`;
  }
  function table({ widths, headers, rows, selectedIdx = -1, act = '' }) {
    const gt = `grid-template-columns:${widths.join(' ')}`;
    const headHtml = headers
      .map((h, i) => `<div class="sf-tbl-h${h.align === 'end' ? ' ta-end' : ''}">${esc(h.label ?? h)}</div>`)
      .join('');
    const bodyHtml = rows
      .map((r, ri) => {
        const cells = r
          .map((c, ci) => {
            const align = headers[ci] && headers[ci].align === 'end' ? ' ta-end' : '';
            return `<div class="sf-tbl-c${align}">${c && c.__html ? c.__html : esc(c)}</div>`;
          })
          .join('');
        const sel = ri === selectedIdx ? ' sel' : '';
        const last = ri === rows.length - 1 ? ' last' : '';
        const attr = act ? ` data-act="${esc(act)}" data-idx="${ri}" role="button" tabindex="0"` : '';
        return `<div class="sf-tbl-row${sel}${last}" style="${gt}"${attr}>${cells}</div>`;
      })
      .join('');
    return `<div class="sf-table selectable"><div class="sf-tbl" style="${gt}"><div class="sf-tbl-row">${headHtml}</div><div class="sf-tbl-body">${bodyHtml}</div></div></div>`;
  }
  function html(s) {
    return { __html: s };
  }
  function card({ title, meta, icon, end, body, tone, cls = '', noHead = false }) {
    const head = noHead
      ? ''
      : `<div class="sf-card-head">${icon ? `<span class="sf-card-ic">${I().svg(icon, 'ico')}</span>` : ''}<div class="sf-head">${title || ''}${meta ? ` <span class="mk-muted">${esc(meta)}</span>` : ''}</div>${end ? `<div class="sf-card-end">${end}</div>` : ''}</div>`;
    const toneAttr = tone ? ` data-tone="${esc(tone)}"` : '';
    return `<div class="sf-card ${icon ? '' : 'noic'} ${cls}"${toneAttr}>${head}<div class="sf-card-body">${body}</div></div>`;
  }
  function kv(rows, keyW = '96px') {
    return `<div class="sf-kv" style="--sf-key-width:${keyW}">${rows
      .map((r) => `<div class="sf-kv-item"><span class="sf-kv-k">${esc(r[0])}</span><span class="sf-kv-v">${r[1] && r[1].__html ? r[1].__html : esc(r[1])}</span></div>`)
      .join('')}</div>`;
  }
  function meter(pct, tone = '') {
    const p = Math.max(0, Math.min(100, pct));
    return `<div class="mk-meter ${tone}"><i style="width:${p}%"></i></div>`;
  }
  function dot(cls = '') {
    return `<span class="mk-dot ${cls}"></span>`;
  }

  // Vector evidence screenshots drawn with Tern theme tokens (adapt automatically to light/dark).
  function iosShotSvg(opts = {}) {
    const refreshing = opts.refreshing !== false;
    return `<svg viewBox="0 0 280 520" xmlns="http://www.w3.org/2000/svg" role="img" aria-label="iOS 模拟器验证截图">
      <rect width="280" height="520" fill="var(--bg-3)"/>
      <text x="24" y="26" font-family="Geist,sans-serif" font-weight="600" font-size="12" fill="var(--t1)">9:41</text>
      <rect x="94" y="9" width="92" height="25" rx="13" fill="#000"/>
      <rect x="224" y="14" width="22" height="11" rx="3" fill="none" stroke="var(--t2)" stroke-width="1"/><rect x="226" y="16" width="15" height="7" rx="1.5" fill="var(--t2)"/><rect x="247" y="17" width="2" height="5" rx="1" fill="var(--t2)"/>
      <text x="20" y="74" font-family="Geist,sans-serif" font-weight="700" font-size="26" letter-spacing="-0.6" fill="var(--t1)">行情 Feed</text>
      <circle cx="248" cy="65" r="14" fill="var(--fill-2)"/>
      <path d="M243 65h10M248 60v10" stroke="var(--t1)" stroke-width="1.5" stroke-linecap="round"/>
      ${refreshing ? `<rect x="92" y="86" width="96" height="24" rx="12" fill="var(--bg-4)" stroke="var(--l2)"/><circle cx="106" cy="98" r="5" fill="none" stroke="var(--accent)" stroke-width="2" stroke-dasharray="20 12"/><text x="116" y="102" font-family="Geist,sans-serif" font-size="10.5" fill="var(--t2)">已更新报价</text>` : ''}
      <rect x="20" y="120" width="240" height="58" rx="10" fill="var(--bg-4)" stroke="var(--l1)"/>
      <rect x="32" y="132" width="64" height="11" rx="3" fill="var(--fill-3)"/><rect x="32" y="150" width="96" height="9" rx="3" fill="var(--fill-2)"/>
      <rect x="206" y="134" width="42" height="28" rx="6" fill="var(--fill-2)"/>
      ${[
        { s: 'NVDA', n: '英伟达', p: '182.46', c: '+3.12%', up: true, pts: '0,22 12,18 24,19 36,12 48,14 60,6 72,4' },
        { s: 'AAPL', n: '苹果', p: '268.15', c: '+0.84%', up: true, pts: '0,20 12,21 24,15 36,16 48,11 60,12 72,8' },
        { s: '0700.HK', n: '腾讯控股', p: '618.50', c: '-0.42%', up: false, pts: '0,8 12,10 24,9 36,14 48,13 60,18 72,21' },
      ]
        .map((r, i) => {
          const y = 190 + i * 64;
          const tone = r.up ? 'var(--ok)' : 'var(--bad)';
          const tInk = r.up ? 'var(--ok-ink)' : 'var(--bad-ink)';
          const tBg = r.up ? 'var(--ok-tint)' : 'var(--bad-tint)';
          return `<rect x="20" y="${y}" width="240" height="56" rx="10" fill="var(--bg-4)" stroke="var(--l1)"/>
            <text x="32" y="${y + 24}" font-family="Geist,sans-serif" font-weight="600" font-size="13" fill="var(--t1)">${r.s}</text>
            <text x="32" y="${y + 41}" font-family="Geist,sans-serif" font-size="11" fill="var(--t3)">${r.n}</text>
            <polyline points="${r.pts}" transform="translate(112,${y + 17})" fill="none" stroke="${tone}" stroke-width="1.6"/>
            <text x="188" y="${y + 23}" font-family="Geist,sans-serif" font-weight="600" font-size="12.5" fill="var(--t1)" font-variant-numeric="tabular-nums">${r.p}</text>
            <rect x="188" y="${y + 29}" width="60" height="18" rx="4" fill="${tBg}"/>
            <text x="218" y="${y + 41}" text-anchor="middle" font-family="Geist,sans-serif" font-weight="500" font-size="10.5" fill="${tInk}" font-variant-numeric="tabular-nums">${r.c}</text>`;
        })
        .join('')}
      <line x1="0" y1="452" x2="280" y2="452" stroke="var(--l1)"/>
      <rect y="452" width="280" height="68" fill="var(--bg-2)"/>
      ${[
        { x: 52, label: '行情', on: true },
        { x: 140, label: '自选', on: false },
        { x: 228, label: '设置', on: false },
      ]
        .map((t) => {
          const col = t.on ? 'var(--accent-ink)' : 'var(--t3)';
          return `<rect x="${t.x - 8}" y="464" width="16" height="13" rx="3" fill="none" stroke="${col}" stroke-width="1.5"/><text x="${t.x}" y="493" text-anchor="middle" font-family="Geist,sans-serif" font-size="10.5" fill="${col}">${t.label}</text>`;
        })
        .join('')}
      <rect x="90" y="508" width="100" height="4" rx="2" fill="var(--t3)"/>
    </svg>`;
  }

  function androidShotSvg() {
    return `<svg viewBox="0 0 280 520" xmlns="http://www.w3.org/2000/svg" role="img" aria-label="Android 模拟器验证截图">
      <rect width="280" height="520" fill="var(--bg-2)"/>
      <text x="22" y="24" font-family="Geist,sans-serif" font-weight="500" font-size="11" fill="var(--t1)">09:41</text>
      <rect x="232" y="13" width="26" height="12" rx="3" fill="none" stroke="var(--t2)"/><rect x="235" y="16" width="18" height="6" fill="var(--t2)"/>
      <rect x="16" y="40" width="248" height="52" rx="12" fill="var(--bg-4)"/>
      <text x="30" y="72" font-family="Geist,sans-serif" font-weight="600" font-size="19" fill="var(--t1)">行情 Feed</text>
      <circle cx="238" cy="66" r="13" fill="var(--accent-tint)"/><path d="M233 66l4 4 7-8" stroke="var(--accent-ink)" stroke-width="2" fill="none" stroke-linecap="round"/>
      <rect x="16" y="106" width="248" height="30" rx="15" fill="var(--ok-tint)"/>
      <text x="140" y="125" text-anchor="middle" font-family="Geist,sans-serif" font-size="11.5" font-weight="500" fill="var(--ok-ink)">下拉刷新完成 · 已同步 18 条报价</text>
      ${[
        { s: 'NVDA', n: '英伟达', p: '182.46', c: '+3.12%', up: true },
        { s: 'AAPL', n: '苹果', p: '268.15', c: '+0.84%', up: true },
        { s: '0700.HK', n: '腾讯控股', p: '618.50', c: '-0.42%', up: false },
        { s: 'MSFT', n: '微软', p: '512.80', c: '+1.05%', up: true },
      ]
        .map((r, i) => {
          const y = 152 + i * 68;
          const tInk = r.up ? 'var(--ok-ink)' : 'var(--bad-ink)';
          const tBg = r.up ? 'var(--ok-tint)' : 'var(--bad-tint)';
          return `<rect x="16" y="${y}" width="248" height="60" rx="12" fill="var(--bg-3)" stroke="var(--l1)"/>
            <circle cx="44" cy="${y + 30}" r="15" fill="var(--fill-2)"/><text x="44" y="${y + 34}" text-anchor="middle" font-family="Geist,sans-serif" font-weight="600" font-size="10" fill="var(--t1)">${r.s.slice(0, 1)}</text>
            <text x="68" y="${y + 27}" font-family="Geist,sans-serif" font-weight="600" font-size="12.5" fill="var(--t1)">${r.s}</text>
            <text x="68" y="${y + 43}" font-family="Geist,sans-serif" font-size="11" fill="var(--t3)">${r.n}</text>
            <text x="182" y="${y + 26}" font-family="Geist,sans-serif" font-weight="600" font-size="12.5" fill="var(--t1)">${r.p}</text>
            <rect x="180" y="${y + 32}" width="68" height="19" rx="5" fill="${tBg}"/>
            <text x="214" y="${y + 45}" text-anchor="middle" font-family="Geist,sans-serif" font-size="10.5" font-weight="500" fill="${tInk}">${r.c}</text>`;
        })
        .join('')}
      <rect x="16" y="442" width="248" height="54" rx="16" fill="var(--bg-4)"/>
      <text x="62" y="474" text-anchor="middle" font-family="Geist,sans-serif" font-size="11" font-weight="600" fill="var(--accent-ink)">行情</text>
      <text x="140" y="474" text-anchor="middle" font-family="Geist,sans-serif" font-size="11" fill="var(--t3)">自选</text>
      <text x="218" y="474" text-anchor="middle" font-family="Geist,sans-serif" font-size="11" fill="var(--t3)">我的</text>
      <rect x="95" y="508" width="90" height="4" rx="2" fill="var(--t3)"/>
    </svg>`;
  }

  root.WORKSTATION_MK = {
    esc,
    badge,
    soft,
    btn,
    iconBtn,
    tabs,
    seg,
    stats,
    table,
    html,
    card,
    kv,
    meter,
    dot,
    ico: (n, c) => I().svg(n, c),
    iosShotSvg,
    androidShotSvg,
  };

  // =====================================================================
  // Mockup 1: Tern Desktop Native Workspace
  // =====================================================================
  const TASKS = [
    { id: 't-feed', name: 'Feed 下拉刷新与骨架屏', driver: 'omp · RPC', th: 'e6b2d91', cost: '$1.86', st: 'working', stText: '双端验证 / CI', branch: 'workstation/feed-refresh-e6b2', device: 'Workstation-iPhone-16 · token 3' },
    { id: 't-deeplink', name: 'Android 深链路由修复', driver: 'ACP · Claude', th: '2bd19c0', cost: '$0.94', st: 'warn', stText: '等待 Gate 审批', branch: 'workstation/dl-router-2bd1', device: 'workstation_pixel_8 · 待领取' },
    { id: 't-skeleton', name: '设置页骨架屏补全', driver: 'omp · RPC', th: '77aa10e', cost: '$2.31', st: 'ok', stText: 'CI 绿 · 待合并', branch: 'workstation/settings-sk-77aa', device: '已释放租约' },
    { id: 't-push', name: '推送通知权限弹窗', driver: 'omp · RPC', th: '0c19f3a', cost: '$0.12', st: 'idle', stText: '排队等待依赖', branch: 'workstation/push-perm-0c19', device: '未分配' },
  ];

  function buildDesktopState(scene) {
    const base = {
      scene,
      wsMode: 'single',
      selectedRepoIdx: 0,
      tab: scene === 'gate' ? 'gates' : scene === 'ready' ? 'mr' : 'overview',
      selectedRow: 0,
      filter: 'all',
      resolved: {}, // gateId -> { choice, actor }
      dismissedAnno: false,
      noteText: '',
      shotPlatform: 'ios',
      extraChat: [],
      toast: null,
      interrupted: false,
      ciLoops: scene === 'ci-fail' ? 1 : scene === 'ready' ? 1 : 0,
    };
    return base;
  }

  function openGates(state) {
    const g1Open = !state.resolved['gate-push'];
    const g2Open = !state.resolved['gate-pool'];
    return { g1Open, g2Open, count: (g1Open ? 1 : 0) + (g2Open ? 1 : 0) };
  }

  function gateCard(opts) {
    const { id, title, riskTone, riskText, desc, metaRows, isOpen, res, noteKey } = opts;
    const noteInput = `<input class="mk-touch-input" style="min-height:34px;padding:6px 10px;font-size:12.5px" aria-label="审批备注（可选）" placeholder="审批备注（可选，随决议写入审计）" data-note-for="${esc(id)}" value="${esc(opts.noteVal || '')}"/>`;
    let bodyHtml = `<div class="mk-muted" style="font-size:12px;line-height:17px">${esc(desc)}</div>` + root.WORKSTATION_MK.kv(metaRows, '86px');
    let end;
    if (isOpen) {
      bodyHtml += noteInput;
      end = `${btn('批准本次', 'gate-approve', { variant: 'primary', extra: `data-gate="${esc(id)}"` })}${btn('拒绝', 'gate-reject', { variant: 'quiet', extra: `data-gate="${esc(id)}"` })}`;
    } else {
      const ok = res.choice === 'approve';
      bodyHtml += `<div class="mk-inline-note ${ok ? 'ok' : 'warn'}" style="margin-top:2px">${ok ? '已批准' : '已拒绝'} · 决议人 ${esc(res.actor)}${res.note ? ` · 备注：${esc(res.note)}` : ''}<div class="mk-muted" style="font-size:11.5px;margin-top:2px">账本已落盘（resolution_json）· 重复同 choice 提交直接返回原结果</div></div>`;
      end = `${btn('再次提交相同决议', 'gate-idem', { variant: 'quiet', extra: `data-gate="${esc(id)}"` })}`;
    }
    const actionRow = `<div class="mk-anno-actions" style="margin-top:2px">${end}</div>`;
    return root.WORKSTATION_MK.card({
      title: esc(title),
      icon: 'shield',
      end: root.WORKSTATION_MK.badge(riskText, riskTone) + ' ' + (isOpen ? root.WORKSTATION_MK.badge('open', 'warning') : root.WORKSTATION_MK.badge('resolved', 'success')),
      body: bodyHtml + actionRow + `<div class="mk-muted" style="font-size:11.5px">超时策略 pause_safe · 15 分钟无响应安全暂停（不擅自选默认项）</div>`,
      cls: isOpen ? '' : 'gate-done',
    });
  }

  // ---------------- Multi-repo workspace & ChangeSet mock data / views ----------------
  const REPOS_MULTI = [
    { id: 'shared-kmp', relPath: 'shared/kmp', mode: 'worktree', branch: 'workstation/feed-refresh', th: '9c1a20f', hasChanges: true, desc: '共享下拉刷新状态机与单元测试（冻结基线 + 本次实现）', mr: '!310', project: 'demo/shared-kmp', head: '5d21aa0', mergeOrder: 1 },
    { id: 'ios-client', relPath: 'ios-client', mode: 'worktree', branch: 'workstation/feed-refresh', th: 'e6b2d91', hasChanges: true, desc: 'iOS Feed 骨架屏与下拉刷新绑定（引用了隔离的 ../shared/kmp）', mr: '!482', project: 'demo/ios-client', head: '9f3a71c', mergeOrder: 2 },
    { id: 'android-app', relPath: 'android-client', mode: 'worktree', branch: 'workstation/feed-refresh', th: '7f4c612', hasChanges: true, desc: 'Android 下拉刷新与 375pt 窄屏溢出修复', mr: '!198', project: 'demo/android-app', head: '77c9e10', mergeOrder: 3 },
    { id: 'ui-tokens-pod', relPath: 'pods/Tokens', mode: 'reflink', branch: '—（无分支改动）', th: '08de551', hasChanges: false, desc: 'Pod 仓因路径绑定要求快照隔离：APFS cp -Rc 克隆（.git 为目录已校验安全），本次未改代码' },
    { id: 'build-tools', relPath: 'tools/build', mode: 'worktree', branch: '—（无分支改动）', th: 'b2019aa', hasChanges: false, desc: '构建脚本独立 worktree 只读隔离，本次未改代码' },
  ];

  function repoCiInfo(r, state) {
    const sc = state.scene;
    if (r.id === 'shared-kmp') return { tone: 'ok', label: 'CI 绿 · 绿保持有效', softCls: 'ok', detail: 'head 5d21aa0 未变（iOS 自修不重跑它）' };
    if (r.id === 'android-app') {
      if (sc === 'running') return { tone: 'accent', label: 'CI 运行中', softCls: 'accent', detail: '跟踪 head 77c9e10 pipeline' };
      return { tone: 'ok', label: 'CI 绿', softCls: 'ok', detail: 'head 77c9e10 pipeline passed' };
    }
    // ios-client
    if (sc === 'ci-fail') return { tone: 'bad', label: 'CI 红 · 定向自修中', softCls: 'bad', detail: `只修 ios-client（第 ${state.ciLoops} / 3 轮）· 当前 head 3c91d2e` };
    if (sc === 'running') return { tone: 'accent', label: 'waiting_ci 跟踪中', softCls: 'accent', detail: '跟踪 head 9f3a71c pipeline' };
    if (sc === 'gate') return { tone: 'warn', label: '等待 push 审批', softCls: 'warn', detail: 'Gate 批准后才 push 与建 MR' };
    return { tone: 'ok', label: 'CI 绿', softCls: 'ok', detail: 'head 9f3a71c pipeline passed' };
  }

  function renderMultiMcTab(state) {
    const M = root.WORKSTATION_MK;
    const changedRepos = REPOS_MULTI.filter((r) => r.hasChanges);

    if (state.tab === 'overview') {
      const tbl = M.table({
        widths: ['minmax(150px,2fr)', '90px', '90px', '80px', '120px'],
        headers: ['子仓库（relPath）', '隔离方式', '有改动', 'treeHash', '状态'],
        rows: REPOS_MULTI.map((r) => [
          M.html(`<span style="font-weight:550;color:var(--t1)">${r.relPath}</span>`),
          M.html(r.mode === 'reflink' ? M.soft('reflink CoW', 'warn') : M.soft('worktree', 'accent')),
          M.html(r.hasChanges ? M.soft('是', 'ok') : M.soft('未改', '')),
          M.html(`<span class="mk-tabular">${r.th}</span>`),
          M.html(r.hasChanges ? `<span class="mk-tone-ok">纳入 ChangeSet</span>` : `<span class="mk-muted">隔离但不建 MR</span>`),
        ]),
        selectedIdx: state.selectedRepoIdx,
        act: 'select-repo',
      });
      const sel = REPOS_MULTI[state.selectedRepoIdx] || REPOS_MULTI[0];
      const detail = M.card({
        title: sel.relPath,
        meta: 'BoundRepo 详情',
        icon: 'git-branch',
        end: sel.mode === 'reflink' ? M.badge('reflink 快照', 'warning') : M.badge('worktree', 'accent'),
        body:
          M.kv([
            ['relPath 布局', M.html(`<span class="mk-tabular">workstation/${sel.relPath}</span>`)],
            ['相对引用检查', '原工程相同 relPath 布局 → ../shared/kmp 指向隔离副本'],
            ['基线冻结', 'includeBaselineChanges: true（已叠加启动时未提交基线）'],
            ['本仓 treeHash', M.html(`<span class="mk-tabular">${sel.th}</span>`)],
            ['交付处置', sel.hasChanges ? `push workstation/feed-refresh → Draft MR ${sel.mr}` : '无 diff → 不建分支、不建 MR'],
          ], '88px'),
      });
      return `
        ${M.stats([
          { label: '工程拓扑', value: 'multi-git', sub: '工作区含 5 个独立 .git 仓' },
          { label: '隔离组合', value: '4 + 1', sub: '4 worktree + 1 reflink 混合' },
          { label: '纳入 ChangeSet', value: String(changedRepos.length), sub: '3 个仓有改动 · 2 个仓只隔离' },
          { label: '复合代码指纹', value: 'cs:8f2e19', sub: 'compositeHash · 全仓对齐' },
        ])}
        <div class="mk-inline-note info">多仓关键保证：每个仓都在任务隔离根下按<strong>原 relPath</strong> 建独立工作区（worktree 或 CoW 快照），因此 ios-client 引用 ../shared/kmp 时用的是隔离副本，绝不会串回你主目录正在改的仓库。</div>
        <div class="mk-md"><div class="mk-table-wrap">${tbl}</div>${detail}</div>`;
    }

    if (state.tab === 'detail') {
      const rows = REPOS_MULTI.map((r) => [
        M.html(`<span style="font-weight:550;color:var(--t1)">${r.relPath}</span>`),
        M.html(r.mode === 'reflink' ? M.soft('reflink', 'warn') : M.soft('worktree', 'accent')),
        M.html(`<span class="mk-tabular">${r.branch}</span>`),
        M.html(`<span class="mk-tabular">${r.th}</span>`),
        M.html(r.hasChanges ? M.soft('有 diff', 'ok') : M.soft('只读未改')),
      ]);
      const tbl = M.table({
        widths: ['minmax(140px,1.5fr)', '88px', 'minmax(130px,1.5fr)', '80px', '90px'],
        headers: ['relPath', '模式', '分支', 'treeHash', '改动'],
        rows,
        selectedIdx: state.selectedRepoIdx,
        act: 'select-repo',
      });
      const sel = REPOS_MULTI[state.selectedRepoIdx] || REPOS_MULTI[0];
      return `
        ${M.card({
          title: 'WorkspaceSet 仓库绑定（5 个独立 git 仓）',
          meta: '任务隔离根 ~/.workstation/tasks/t-feed/workstation/',
          icon: 'layers',
          end: M.badge('active_writer 各自隔离', 'success'),
          body: tbl + `<div class="mk-muted" style="font-size:12px">点击任意一行查看该仓绑定详情；worktrees 表与 workspace_set_repos 一一对应记录 isolated_dir、mode 与 baseline_tree_hash。</div>`,
        })}
        ${M.card({
          title: `选中仓库：${sel.relPath}`,
          icon: 'box',
          body: `<div style="font-size:12.5px;line-height:19px">${M.esc(sel.desc)}</div>` + M.kv([
            ['original_root', M.html(`<span class="mk-tabular">/Users/dev/work/client-suite/${sel.relPath}</span>`)],
            ['isolated_dir', M.html(`<span class="mk-tabular">~/.workstation/.../workstation/${sel.relPath}</span>`)],
            ['释放保护', 'release 仅清理本任务 DB 登记的 isolated_dir；原仓 refs 与未提交文件不动'],
          ], '96px'),
        })}`;
    }

    if (state.tab === 'evidence') {
      const rows = [
        [M.html('KMP 共享层纯单测（JUnit）'), M.html(M.soft('scope: repo[kmp]', 'accent')), M.html('<span class="mk-tabular">9c1a20f</span>'), M.html(M.badge('有效', 'success')), 'kmp CI / JVM test'],
        [M.html('iOS 模拟器下拉 UI 验证'), M.html(M.soft('scope: composite', 'warn')), M.html('<span class="mk-tabular">cs:8f2e19</span>'), M.html(state.scene === 'running' ? M.badge('待最新 composite 重跑', 'warning') : M.badge('有效', 'success')), 'Workstation-iPhone-16 · baguette'],
        [M.html('Android 模拟器下拉 UI 验证'), M.html(M.soft('scope: composite', 'warn')), M.html('<span class="mk-tabular">cs:8f2e19</span>'), M.html(state.scene === 'running' ? M.badge('验证中', 'pending') : M.badge('有效', 'success')), 'workstation_pixel_8 · sim-use'],
      ];
      return `
        ${M.card({
          title: '多仓复合代码快照 WorkspaceSnapshot',
          icon: 'database',
          body: M.kv([
            ['compositeHash', M.html('<span class="mk-tabular">sha256:8f2e19c04a77…</span>')],
            ['规范化输入', M.html('<span class="mk-tabular">android-app\\0 7f4c… · ios-client\\0 e6b2… · shared-kmp\\0 9c1a…</span>（按 repoId 排序）')],
            ['临时索引保护', '每个仓计算均用独立 GIT_INDEX_FILE，不修改原仓 .git/index'],
          ], '100px'),
        })}
        <div class="mk-inline-note info">Evidence 粒度优化：KMP 纯 JVM 单测只声明 scope 为 <strong>repo[shared-kmp]</strong>，所以刚才 iOS 仓自修改代码时 KMP 报告依然有效、不重跑；跨仓端到端 UI 验证声明 scope 为 <strong>composite</strong>，随 compositeHash 严格对齐。</div>
        ${M.table({
          widths: ['minmax(170px,1.7fr)', '140px', '96px', '130px', '140px'],
          headers: ['验证证据', '绑定范围 scope', '绑定指纹', '新鲜度', '执行来源'],
          rows,
        })}`;
    }

    // MR tab -> ChangeSet multi-MR view
    const ciRows = changedRepos.map((r) => {
      const ci = repoCiInfo(r, state);
      return [
        M.html(`<div style="font-weight:600;color:var(--t1)">${r.project} ${r.mr}</div><div class="mk-muted" style="font-size:11px">分支 ${r.branch}</div>`),
        M.html(`<span class="mk-tabular">${r.id === 'ios-client' && state.scene === 'ci-fail' ? '3c91d2e' : r.head}</span>`),
        M.html(M.soft(ci.label, ci.softCls)),
        M.html(`<span style="color:var(--t2)">${ci.detail}</span>`),
        M.html(M.soft('Draft · opened', 'accent')),
      ];
    });
    const allReady = state.scene === 'ready';
    const linksCard = M.card({
      title: 'MR 描述中的跨仓链接矩阵（marker 段预览）',
      meta: '<!-- workstation-changeset:CS-1042 --> 原位 upsert · 仅 1 处',
      icon: 'link',
      body: `<div class="mk-flat-list">
        ${changedRepos.map((r) => `<div class="mk-flat-row" style="min-height:38px;padding:8px 10px"><span class="mk-badge-soft accent">${r.mergeOrder}</span><span style="flex:1;font-weight:550">${r.project} ${r.mr}</span><span class="mk-muted mk-tabular" style="font-size:11.5px">${r.id === 'ios-client' && state.scene === 'ci-fail' ? '3c91d2e' : r.head}</span><span class="mk-muted" style="font-size:11.5px">${repoCiInfo(r, state).label.split(' ')[0]}</span></div>`).join('')}
      </div>
      <div class="mk-muted" style="font-size:11.5px;margin-top:6px">建议合并顺序：1. shared/kmp（先合共享库）→ 2. ios-client / 3. android-app（互不依赖可并列）。仅更新 marker 段，保留手写描述正文。</div>`,
    });
    return `
      <div class="mk-mc-head">
        <div><span class="mk-mc-title">跨仓变更集 ChangeSet CS-1042</span> <span class="mk-muted">· 统一分支 workstation/feed-refresh · 3 个 Draft MR</span></div>
        ${allReady ? M.badge('全部 Draft MR + CI 绿 · 已停止', 'success') : M.badge('交付进行中', 'pending')}
      </div>
      ${allReady
        ? `<div class="mk-inline-note ok"><strong>ChangeSet 全部 Draft MR + 精确 headSha CI 已全绿。</strong>工作台不会自动 merge 任何一个 MR，请按建议顺序人工审阅合并。</div>`
        : state.scene === 'ci-fail'
          ? `<div class="mk-inline-note warn">ios-client CI 红，正在定向自修：只修 ios-client 代码并只重推 ios-client（第 ${state.ciLoops} / 3 轮）。shared-kmp 与 android-app 的 head 未变，它们的绿 CI 保持有效不重跑。</div>`
          : `<div class="mk-inline-note info">ChangeSet 按各 MR 精确 headSha 聚合跟踪 CI；全部 MR 最新 head 全绿后停止，不自动 merge。</div>`}
      ${M.table({
        widths: ['minmax(175px,1.6fr)', '78px', '135px', 'minmax(160px,1.5fr)', '96px'],
        headers: ['Draft MR（仅改动仓）', 'head', 'CI 状态', '聚合说明', 'MR 状态'],
        rows: ciRows,
      })}
      ${linksCard}
      <div class="mk-inline-note">未创建空 MR 的仓库：<strong>pods/Tokens</strong>（reflink CoW 快照隔离）与 <strong>tools/build</strong>（worktree 隔离）本次 hasChanges=false，按 ChangeSet 规则不建空 commit、不 push、不建空 MR。</div>`;
  }

  function renderMcTab(state) {
    const M = root.WORKSTATION_MK;
    const sc = state.scene;
    const gates = openGates(state);
    const selTask = TASKS[state.selectedRow] || TASKS[0];

    if (state.wsMode === 'multi' && state.tab !== 'gates') {
      return renderMultiMcTab(state);
    }

    if (state.tab === 'overview') {
      const rows = TASKS.filter((t) => {
        if (state.filter === 'attention') return t.st === 'warn' || (t.id === 't-feed' && sc !== 'ready');
        if (state.filter === 'working') return t.st === 'working';
        return true;
      });
      const filteredIdx = rows.indexOf(selTask);
      const rowHtml = rows.map((t) => {
        const dotCls = t.st === 'ok' ? 'ok' : t.st === 'warn' ? 'warn' : t.st === 'working' ? 'live' : '';
        return [
          M.html(`<span class="mk-cell-row">${M.dot(dotCls)}<span style="overflow:hidden;text-overflow:ellipsis">${M.esc(t.name)}</span></span>`),
          M.html(M.soft(t.driver, t.driver.startsWith('omp') ? 'accent' : '')),
          M.html(`<span class="mk-tabular">${t.th}</span>`),
          M.html(`<span class="mk-tabular">${t.cost}</span>`),
          M.html(`<span class="${t.st === 'ok' ? 'mk-tone-ok' : t.st === 'warn' ? 'mk-tone-warn' : t.st === 'working' ? 'mk-tone-accent' : 'mk-muted'}">${M.esc(t.id === 't-feed' ? (sc === 'ready' ? 'CI 绿 · 待合并' : t.stText) : t.stText)}</span>`),
        ];
      });
      const tbl = M.table({
        widths: ['minmax(150px,2.2fr)', '96px', '72px', '56px', '112px'],
        headers: ['任务', 'Harness', 'treeHash', '花费', '状态'],
        rows: rowHtml,
        selectedIdx: Math.max(0, filteredIdx),
        act: 'select-task',
      });
      const detail = M.card({
        title: M.esc(selTask.name),
        meta: selTask.id,
        icon: 'box',
        end: btn(sc === 'gate' || selTask.st === 'warn' ? '处理审批' : '查看详情', sc === 'gate' || selTask.st === 'warn' ? 'goto-tab' : 'goto-tab', {
          variant: 'primary',
          extra: `data-tab="${selTask.st === 'warn' ? 'gates' : 'detail'}"`,
        }),
        body:
          M.kv([
            ['目标', '下拉刷新 + 骨架屏，iOS/Android 双端验证，交付 Draft MR'],
            ['工作分支', M.html(`<span class="mk-tabular">${M.esc(selTask.branch)}</span>`)],
            ['代码 treeHash', M.html(`<span class="mk-tabular">${selTask.th}</span> ${M.badge('与现场一致', 'success')}`)],
            ['设备租约', M.html(`<span class="mk-tabular">${M.esc(selTask.device)}</span>`)],
            ['自治策略', 'A3 · 高危写操作仍需确认'],
          ], '80px') + `<div style="margin-top:4px;font-size:12px;color:var(--t3)">本任务预算 $1.86 / $20.00</div>` + M.meter(9.3, ''),
      });
      return `
        ${M.stats([
          { label: '进行中任务', value: sc === 'ready' ? '2' : '3', sub: '2 本机 · 1 远程 Runner' },
          { label: '待处理审批', value: String(gates.count), sub: gates.count ? '需要你的决定' : '全部已处理', tone: gates.count ? 'warning' : '' },
          { label: '验证通过率', value: sc === 'ci-fail' ? '86%' : '100%', sub: '仅统计新鲜 treeHash 证据' },
          { label: '累计模型花费', value: sc === 'ready' ? '$4.12' : '$1.86', sub: '预算上限 $20.00' },
        ])}
        <div class="mk-filter-bar">
          <span class="mk-muted-note">每个任务在独立 worktree 执行，通过事件账本实时投影到此处</span>
          ${M.seg([
            { id: 'all', label: '全部' },
            { id: 'attention', label: '需关注' },
            { id: 'working', label: '运行中' },
          ], state.filter, 'set-filter')}
        </div>
        <div class="mk-md">
          <div class="mk-table-wrap">${tbl}</div>
          ${detail}
        </div>`;
    }

    if (state.tab === 'detail') {
      const planSteps = [
        { t: '分析现有 Feed 数据流与验收契约（protectedPaths 已声明）', done: true },
        { t: '实现 PullRefreshController 与骨架屏占位视图', done: true },
        { t: '编写并运行单测（首轮失败已自修通过）', done: sc !== 'running' },
        { t: 'iOS 与 Android 模拟器执行下拉与断言、修复布局溢出', done: sc === 'ready' || sc === 'ci-fail' },
        { t: '创建 Draft MR 并跟踪精确 headSha CI 至绿', done: sc === 'ready' },
      ];
      const stepsHtml = `<div class="mk-steps">${planSteps
        .map((s, i) => {
          const cls = s.done ? 'done' : i === planSteps.findIndex((x) => !x.done) ? 'active' : '';
          const ic = s.done ? M.ico('check-circle', 'ico sm mk-tone-ok') : M.ico('circle', 'ico sm mk-muted');
          return `<div class="mk-step ${cls}">${ic}<span>${M.esc(s.t)}</span></div>`;
        })
        .join('')}</div>`;
      return `
        <div class="mk-mc-head">
          <div><span class="mk-mc-title">Feed 下拉刷新与骨架屏</span> <span class="mk-muted">· 计划 v3 · 验收契约 4 条</span></div>
          <div class="mk-chip-wrap">${btn(state.interrupted ? '已中断（已 settle）' : 'Interrupt 中断', 'mock-interrupt', { variant: 'quiet', disabled: state.interrupted })}</div>
        </div>
        <div class="mk-md">
          ${M.card({
            title: '执行计划与进度',
            meta: 'Plan DAG · 5 节点',
            icon: 'route',
            end: M.badge(sc === 'ready' ? '已完成' : state.interrupted ? '已暂停' : '进行中', sc === 'ready' ? 'success' : state.interrupted ? 'warning' : 'pending'),
            body: stepsHtml + `<div class="mk-rule-note">Yield Governor</div><div class="mk-muted" style="font-size:12px">长等待阶段（如 waiting_ci）挂起并释放模型槽位，事件到达或定时器到期唤醒，不空转轮询。</div>`,
          })}
          <div style="display:flex;flex-direction:column;gap:12px">
            ${M.card({
              title: '验收契约与现场',
              icon: 'shield-check',
              body: M.kv([
                ['验收 1', '下拉后触发 loadLatest 并刷新时间戳'],
                ['验收 2', '首屏加载显示骨架屏而非空白'],
                ['验收 3', 'iOS 26.3 与 Android 35 模拟器断言 pass'],
                ['protectedPaths', M.html(M.soft('Tests/FeedAcceptanceTests.swift', 'warn'))],
                ['当前 treeHash', M.html(`<span class="mk-tabular">${sc === 'running' ? 'c83e70b' : 'e6b2d91'}</span> ${M.badge('一致', 'success')}`)],
              ], '88px'),
            })}
            ${M.card({
              title: '成本与预算',
              icon: 'activity',
              body: `<div style="display:flex;justify-content:space-between;font-size:12.5px"><span>已用 $1.86</span><span class="mk-muted">硬上限 $20.00</span></div>${M.meter(9.3)}<div class="mk-muted" style="font-size:12px;margin-top:4px">Writer $1.32 · Reviewer $0.31 · CI 自修 $0.23 · 子会话成本已去重不计重复</div>`,
            })}
          </div>
        </div>`;
    }

    if (state.tab === 'gates') {
      const cards = [];
      cards.push(gateCard({
        id: 'gate-push',
        title: '请求允许 push 分支到远端 origin',
        riskTone: 'warning',
        riskText: '中风险 · 写外部系统',
        desc: 'omp 准备执行 git push -u origin workstation/feed-refresh-e6b2。分支为工作台任务专用 workstation/* 前缀，非快进会被 Policy 拦截。',
        metaRows: [
          ['Gate ID', M.html('<span class="mk-tabular">gate_01JFB…a91</span>')],
          ['来源任务', 'Feed 下拉刷新与骨架屏'],
          ['选择项', 'approve_once / approve_scope / reject'],
        ],
        isOpen: !state.resolved['gate-push'],
        res: state.resolved['gate-push'],
        noteVal: state.noteText,
      }));
      cards.push(gateCard({
        id: 'gate-pool',
        title: '申请清理并重建卡死的 WS 模拟器',
        riskTone: 'accent',
        riskText: '低风险 · 仅自有池',
        desc: '设备健康检查发现 workstation_pixel_8 租约超时无响应。请求将旧实例标 quarantine 后 shutdown + erase 并重建同名 AVD（已确认 owned_by_workstation_snapshot = true）。',
        metaRows: [
          ['目标设备', M.html('<span class="mk-tabular">workstation_pixel_8 · emulator-5556</span>')],
          ['归属校验', M.html(M.badge('ownedByWorkstation = true', 'success'))],
          ['非目标设备', '用户已有模拟器不受影响（U0 快照保护）'],
        ],
        isOpen: !state.resolved['gate-pool'],
        res: state.resolved['gate-pool'],
      }));
      return `
        <div class="mk-mc-head">
          <div><span class="mk-mc-title">待你决策的审批（${gates.count}）</span></div>
          <div class="mk-muted" style="font-size:12px">Tern 通知 · Mission Control · 远程 Web 三端共享同一 Gate 状态</div>
        </div>
        ${state.conflictMsg ? `<div class="mk-inline-note info">${M.esc(state.conflictMsg)}</div>` : ''}
        ${cards.join('')}`;
    }

    if (state.tab === 'evidence') {
      const staleNote = sc === 'running'
        ? `<div class="mk-inline-note warn">当前代码有新改动（c83e70b → e6b2d91 重算中）：旧 treeHash a91f4c2 上的通过截图已标记 stale 并降低权重展示，不可作为放行依据。</div>`
        : '';
      const rows = [
        [M.html(`${M.dot('ok')}<span style="margin-left:6px">iOS · Workstation-iPhone-16</span>`), 'iOS 26.3', M.html(M.soft('pass · 42/42', 'ok')), M.html(`<span class="mk-tabular">${sc === 'running' ? 'c83e70b' : 'e6b2d91'}</span>`), '38.4s'],
        [M.html(`${M.dot(sc === 'running' ? 'live' : 'ok')}<span style="margin-left:6px">Android · workstation_pixel_8</span>`), 'API 35', M.html(sc === 'running' ? M.soft('running', 'accent') : M.soft('pass · 39/39', 'ok')), M.html(`<span class="mk-tabular">${sc === 'running' ? 'a91f4c2 (stale)' : 'e6b2d91'}</span>`), sc === 'running' ? '执行中' : '29.1s'],
      ];
      const tbl = M.table({
        widths: ['minmax(170px,2fr)', '76px', '118px', '110px', '66px'],
        headers: ['设备 / 模拟器', '系统', '结果', '绑定 treeHash', '耗时'],
        rows,
      });
      const isIos = state.shotPlatform === 'ios';
      const evLeft = `<div class="mk-shot-frame">${isIos ? M.iosShotSvg({ refreshing: true }) : M.androidShotSvg()}</div>`;
      const evRight = `
        <div style="display:flex;flex-direction:column;gap:10px">
          <div class="mk-chip-wrap">
            ${btn('iOS 模拟器截图', 'shot-platform', { variant: isIos ? 'primary' : '', on: isIos, extra: 'data-p="ios"' })}
            ${btn('Android 模拟器截图', 'shot-platform', { variant: !isIos ? 'primary' : '', on: !isIos, extra: 'data-p="android"' })}
          </div>
          ${M.kv([
            ['证据 verdict', M.html(M.badge('pass', 'success'))],
            ['treeHash', M.html('<span class="mk-tabular">e6b2d91…4fa2</span>')],
            ['artifact sha256', M.html('<span class="mk-tabular">8b4e…c210</span>（CAS 已落盘）')],
            ['采集工具', isIos ? 'baguette 0.6.0 · describe-ui + 截图' : 'sim-use + adb screencap'],
          ], '92px')}
          <div class="mk-muted" style="font-size:12px;font-weight:600">describe-ui 关键断言（动作后复核，非只看 ok:true）</div>
          <div class="mk-steps">
            <div class="mk-step done">${M.ico('check-circle', 'ico sm mk-tone-ok')}<span>存在元素 label = "行情 Feed"（导航标题）</span></div>
            <div class="mk-step done">${M.ico('check-circle', 'ico sm mk-tone-ok')}<span>下拉手势后存在 toast / 状态 "已更新报价"</span></div>
            <div class="mk-step done">${M.ico('check-circle', 'ico sm mk-tone-ok')}<span>列表行数 = 18 ≥ 10，且首行报价文本已变更</span></div>
          </div>
        </div>`;
      return `${staleNote}${tbl}<div class="mk-ev-hero">${evLeft}${evRight}</div>`;
    }

    // MR & CI tab
    const isReady = sc === 'ready' || (sc !== 'ci-fail' && sc !== 'gate' && sc !== 'running');
    const ciRunning = sc === 'running' || sc === 'ci-fail';
    const ciFail = sc === 'ci-fail';
    const mrBody = M.kv([
      ['标题', 'Draft: feat(feed): 下拉刷新与骨架屏'],
      ['分支', M.html('<span class="mk-tabular">workstation/feed-refresh-e6b2 → main</span>')],
      ['MR iid', M.html('<span class="mk-tabular">!482</span> · demo/trade-feed')],
      ['精确 headSha', M.html(`<span class="mk-tabular">9f3a71c…b04e</span> ${M.badge('与 pipeline 匹配', 'success')}`)],
      ['报告评论', M.html('1 条（marker 更新，未刷屏） · 截图已内嵌')],
    ], '96px');
    const mrCard = M.card({
      title: 'GitLab Draft MR',
      meta: '幂等 createOrUpdate',
      icon: 'git-pull-request',
      end: `${M.badge('Draft', 'info')} ${ciFail ? M.badge('CI failed', 'error') : ciRunning ? M.badge('CI running', 'pending') : M.badge('CI success', 'success')}`,
      body:
        mrBody +
        (isReady
          ? `<div class="mk-inline-note ok"><strong>已到达交付终点：Draft MR + CI 绿。</strong>工作台已停止自动推进，未执行任何 merge 操作，请你审阅后手动合并。</div>`
          : ciFail
            ? `<div class="mk-inline-note warn">CI 首次失败（testFeedPullToRefresh 断言差异）。正在执行第 <strong>${state.ciLoops} / 3</strong> 轮代码修复，infra 抖动只重试 job 不计轮数。</div>`
            : `<div class="mk-inline-note info">任务正在推进中：完成双端验证与 CI 跟踪后到达交付终点（仍不自动 merge）。</div>`),
    });
    const ciStatus = (st) => M.html(st === 'ok' ? M.soft('success', 'ok') : st === 'run' ? M.soft('running', 'accent') : st === 'fail' ? M.soft('failed', 'bad') : M.soft('pending'));
    const mustBadge = M.html(M.badge('必过', 'neutral'));
    const jobRows = [
      ['lint-and-typecheck', 'lint', ciStatus('ok'), '42s', mustBadge],
      ['build-ios-simulator', 'build', ciStatus('ok'), '3m 12s', mustBadge],
      ['test-ios-simulator', 'test', ciStatus(ciFail ? 'fail' : ciRunning ? 'run' : 'ok'), ciFail ? '1m 48s' : '2m 05s', mustBadge],
      ['test-android-emu', 'test', ciStatus(ciRunning ? 'run' : 'ok'), ciRunning ? '—' : '1m 54s', mustBadge],
    ];
    const jobsTable = M.table({
      widths: ['minmax(160px,2fr)', '70px', '96px', '70px', '80px'],
      headers: ['CI Job', 'Stage', '状态', '耗时', '门禁'],
      rows: jobRows,
    });
    return `
      ${mrCard}
      <div class="mk-filter-bar"><span class="mk-muted-note">只跟踪 MR 当前 headSha 对应的 pipeline；旧提交绿灯不作为依据</span><div class="mk-chip-wrap">${btn('在原生 Diff 审阅', 'open-diff-mock', { variant: 'quiet' })}</div></div>
      ${jobsTable}`;
  }

  function renderChatTranscript(state) {
    const M = root.WORKSTATION_MK;
    const sc = state.scene;
    const parts = [];
    parts.push(`<div class="mk-msg-user"><div class="mk-user-bubble">给 Feed 列表页加上下拉刷新与骨架屏，iOS 和 Android 模拟器都要验证通过，修掉发现的布局溢出问题，最后提 Draft MR 跟到 CI 绿。不要改验收测试，不要自动合并。</div></div>`);

    parts.push(`<div class="mk-msg"><div class="mk-avatar">${M.ico('bot', 'ico sm')}</div><div><div class="mk-msg-head"><span class="mk-msg-author">omp</span><span class="mk-msg-time">14:31 · 已关联 Capsule v2 · 当前 treeHash 已对齐</span></div><div class="mk-msg-body"><div class="mk-prose">我先读了一下现有的 <code>FeedListView</code> 和数据层契约，整理出验收标准和保护测试路径，再分四步实现并在自建模拟器池里跑双端验证。</div></div></div></div>`);

    // Lightweight inline tools (no box per tui rulebook)
    parts.push(`<div class="mk-inline-tool">${M.ico('file', 'ico sm')}<span>Read</span><span class="path">Sources/Feed/FeedListView.swift</span><span class="ln">1–120</span></div>`);
    parts.push(`<div class="mk-inline-tool">${M.ico('search', 'ico sm')}<span>Grep</span><span>refreshControl · 在 Sources 中找到 14 处匹配</span></div>`);

    // Plan checklist tool card
    parts.push(`<div class="sf-tool card"><div class="sf-tool-head"><span class="sf-tool-ic">${M.ico('list')}</span><div class="sf-tool-line"><span class="sf-tool-title">Plan</span><span class="sf-tool-target">4 个工作单元 · 预算 $20 上限</span></div><span class="sf-tool-meta">treeHash e6b2d91</span></div><div class="sf-tool-body"><div class="mk-steps">
      <div class="mk-step done">${M.ico('check-circle', 'ico sm mk-tone-ok')}<span>契约与保护路径声明（Tests/FeedAcceptanceTests.swift）</span></div>
      <div class="mk-step done">${M.ico('check-circle', 'ico sm mk-tone-ok')}<span>实现 PullRefreshController 与骨架屏（首轮单测失败已自修）</span></div>
      <div class="mk-step ${sc === 'running' ? 'active' : 'done'}">${M.ico(sc === 'running' ? 'clock' : 'check-circle', 'ico sm ' + (sc === 'running' ? 'mk-tone-accent' : 'mk-tone-ok'))}<span>模拟器验证：首轮发现 375pt 窄屏价格标签溢出，已改为等宽布局后重跑</span></div>
      <div class="mk-step ${sc === 'ready' ? 'done' : ''}">${M.ico(sc === 'ready' ? 'check-circle' : 'circle', 'ico sm ' + (sc === 'ready' ? 'mk-tone-ok' : 'mk-muted'))}<span>GitLab Draft MR 与 CI 绿交付（不自动 merge）</span></div>
    </div></div></div>`);

    // Edit tool card (framed)
    parts.push(`<div class="sf-tool card"><div class="sf-tool-head"><span class="sf-tool-ic">${M.ico('code')}</span><div class="sf-tool-line"><span class="sf-tool-title">Edit</span><span class="sf-tool-target path">Sources/Feed/PullRefreshController.swift</span></div><span class="sf-tool-meta"><span class="add">+48</span> <span class="del">−12</span></span></div><div class="sf-tool-body"><div class="mk-code-line" style="background:var(--bad-tint)"><span style="color:var(--bad-ink)">−</span>  self.tableView.reloadData()</div><div class="mk-code-line" style="background:var(--ok-tint)"><span style="color:var(--ok-ink)">+</span>  await viewModel.refreshLatest()<br/><span style="color:var(--ok-ink)">+</span>  tableView.reloadSections([0], with: .none)</div><div class="mk-tool-out" style="margin-top:6px">本地单测 · xcodebuild test · 42 tests passed（0.0s flake，treeHash 已重算）</div></div></div>`);

    if (sc === 'running') {
      parts.push(`<div class="sf-tool card st-running"><div class="sf-tool-head"><span class="sf-tool-ic">${M.ico('smartphone')}</span><div class="sf-tool-line"><span class="sf-tool-title">UiVerify</span><span class="sf-tool-target">baguette 在 Workstation-iPhone-16 执行下拉并断言刷新</span></div><span class="sf-tool-meta">live · 12s</span></div><div class="sf-tool-body"><div class="mk-muted" style="font-size:12px">已核对租约 fencingToken=3 · ownedByWorkstation=true · 动作后 describe-ui 断言进行中…</div></div></div>`);
      parts.push(`<div class="mk-msg"><div class="mk-avatar">${M.ico('bot', 'ico sm')}</div><div><div class="mk-msg-head"><span class="mk-msg-author">omp</span><span class="mk-msg-time">运行中可插话</span></div><div class="mk-msg-body"><div class="mk-prose">Android 的 AVD 还在排队等空闲租约。如果你知道期望的下拉文案格式，现在直接告诉我，我会通过 <code>steer</code> 注入当前 turn，不需要取消重跑。</div></div></div></div>`);
    } else if (sc === 'gate') {
      // Inline permission / gate prompt — never a centered dimmed modal
      parts.push(`<div class="sf-tool card st-pending" style="background:var(--accent-tint)"><div class="sf-tool-head"><span class="sf-tool-ic">${M.ico('shield')}</span><div class="sf-tool-line"><span class="sf-tool-title">需要你的批准</span><span class="sf-tool-target">git push -u origin workstation/feed-refresh-e6b2</span></div><span class="sf-tool-meta">A3 策略 · ask_user</span></div><div class="sf-tool-body">
        <div class="mk-prose" style="font-size:12.5px">代码验证已在模拟器跑完，准备推送到远端任务专用分支并创建 Draft MR（不会推 main，也不会自动 merge）。</div>
        <div class="mk-inline-note" style="font-family:var(--mono);font-size:12px">$ git push -u origin workstation/feed-refresh-e6b2<br/># GIT_TERMINAL_PROMPT=0 · 快进核对开启</div>
        <div class="mk-anno-actions">${state.resolved['gate-push'] ? M.badge(state.resolved['gate-push'].choice === 'approve' ? '已批准本次 push' : '已拒绝 push', state.resolved['gate-push'].choice === 'approve' ? 'success' : 'error') + ` <span class="mk-muted" style="font-size:12px">（同步自 Gates 面板或远程 Web）</span>` : `${btn('允许本次', 'gate-approve', { variant: 'primary', extra: 'data-gate="gate-push"' })}${btn('批准 workstation/* 同类', 'gate-approve-scope', { extra: 'data-gate="gate-push"' })}${btn('拒绝', 'gate-reject', { variant: 'quiet', extra: 'data-gate="gate-push"' })}`}</div>
      </div></div>`);
    } else if (sc === 'ci-fail') {
      parts.push(`<div class="sf-tool card st-error"><div class="sf-tool-head"><span class="sf-tool-ic">${M.ico('alert-triangle')}</span><div class="sf-tool-line"><span class="sf-tool-title">GitLab CI</span><span class="sf-tool-target">!482 · test-ios-simulator 失败 · head 3c91d2e</span></div><span class="sf-tool-meta">自修轮次 ${state.ciLoops} / 3</span></div><div class="sf-tool-body">
        <div class="mk-tool-out">Trace tail · job 88412<br/>XCTAssertEqual failed: ("Optional(18)") is not equal to ("Optional(20)") — FeedAcceptanceTests.swift:118<br/>分类：代码失败（非 runner 离线）。infra job 未受影响，无需重试。</div>
        <div class="mk-prose" style="font-size:12.5px">失败原因是 mock 数据源少返回了两条预置报价（测试环境 fixture 与期望差 2，而非修改 protectedPaths）。我正在修正 mock 装配参数并在本地复跑。</div>
      </div></div>`);
    } else {
      parts.push(`<div class="sf-tool card"><div class="sf-tool-head"><span class="sf-tool-ic">${M.ico('git-pull-request')}</span><div class="sf-tool-line"><span class="sf-tool-title">GitLab Draft MR</span><span class="sf-tool-target">!482 · Draft MR + CI 已全绿</span></div><span class="sf-tool-meta">已停止</span></div><div class="sf-tool-body">
        <div class="mk-prose">任务已到达约定终点。<strong>Draft MR !482</strong> 当前 head <code>9f3a71c</code> 对应的 pipeline 全部通过（含 iOS 模拟器与 Android 模拟器测试 job），MR 验证报告里附了双端截图与 treeHash 绑定说明。</div>
        <div class="mk-inline-note ok">我没有执行 merge，也不会自动发布。MR 链接与 1 轮 CI 自修摘要已经写好，请你审阅 diff 后合并。</div>
        <div class="mk-chip-row"><button type="button" class="mk-suggest-chip" data-act="open-diff-mock">在原生 Diff 上查看 AI 批注</button><button type="button" class="mk-suggest-chip" data-act="goto-tab" data-tab="evidence">查看双端验证证据</button><button type="button" class="mk-suggest-chip" data-act="open-omp-mock">对比 omp 原生 TSP 会话</button></div>
      </div></div>`);
    }

    // Gate resolution receipts (synced from any surface)
    for (const [gid, r] of Object.entries(state.resolved)) {
      if (r.logged) continue;
      parts.push(`<div class="mk-rule-note">${r.choice === 'approve' ? '审批已通过' : '审批已拒绝'} · ${gid === 'gate-push' ? 'push 到 workstation/* 分支' : '清理重建 WS 模拟器'} · actor=${M.esc(r.actor)}${r.idem ? ' · 幂等重复已忽略' : ''}</div>`);
    }

    for (const m of state.extraChat) {
      parts.push(`<div class="mk-msg-user"><div class="mk-user-bubble">${M.esc(m.user)}</div></div>`);
      parts.push(`<div class="mk-msg"><div class="mk-avatar">${M.ico('bot', 'ico sm')}</div><div><div class="mk-msg-head"><span class="mk-msg-author">omp</span><span class="mk-msg-time">${sc === 'running' ? 'SteerAck: injected' : '追问已回复'}</span></div><div class="mk-msg-body"><div class="mk-prose">${M.esc(m.reply)}</div></div></div></div>`);
    }
    return parts.join('');
  }

  globalThis.WORKSTATION_MOCKUPS.push({
    id: 'tern-desktop',
    title: 'Tern 桌面原生工作台全景（聊天 + Mission Control 五视图）',
    shortTitle: 'Tern 桌面工作台',
    group: 'mock',
    badge: '主界面设计稿',
    lead: '左侧是 Tern 官方 tern-acpchat 原生聊天（ACP 连接 Core Facade），右侧 Mission Control 既可用 Luau ui.luau 实现，也可用官方 @stencil-hq/tern TSX SDK 渲染为原生 pane（同一组件树）。新增「单仓 / 多仓」切换器：切到多仓工程可看混合隔离（worktree + APFS CoW 快照）、relPath 布局保持、分级 Evidence 与 ChangeSet 多 MR 交付设计。',
    badges: ['Tern 原生 CSS 原样渲染', '单仓 / 多仓双模式可切换', 'ChangeSet 多 MR 定向自修'],
    nativeWidth: 1480,
    nativeHeight: 900,
    notes: [
      ['对应实现', '原生 TSX 主面板：packages/tsp-panes/src/mission-pane.tsx（M2-TSP-02，官方 @stencil-hq/tern）；Luau 伴随视图：clients/tern-plugin/views/*.luau；多仓工作区与 ChangeSet：packages/workspace/src/multi/*（M0-WSM-02/03、M3-WSM-01）与 M4-CHS-01'],
      ['视觉规范', '直接引用 Tern 原生 theme.css / sf-*.css / Geist 字体：无卡片套卡片、无色条左边框、文字按钮 6px 圆角不套胶囊、UI 文本全 Geist（SHA/路径用 tabular-nums）、mono 仅代码'],
      ['交互试试', '顶部先切「多仓工程（混合隔离）」再点「仓库绑定」「ChangeSet (3)」「Evidence」；再切场景看多仓定向自修；也可切回单仓对比'],
    ],
    createState(params = {}) {
      const st = buildDesktopState(params.scene || (params.wsMode === 'multi' ? 'ci-fail' : 'gate'));
      if (params.tab) st.tab = params.tab;
      if (params.shot) st.shotPlatform = params.shot;
      if (params.wsMode === 'multi') {
        st.wsMode = 'multi';
        if (!params.tab) st.tab = 'overview';
      }
      if (params.repo !== undefined) st.selectedRepoIdx = Number(params.repo) || 0;
      return st;
    },
    renderToolbar(state) {
      const M = root.WORKSTATION_MK;
      const isMulti = state.wsMode === 'multi';
      return `
        <span class="lbl">工程形态</span>
        ${M.seg([
          { id: 'single', label: '单仓 worktree' },
          { id: 'multi', label: '多仓工程（混合隔离）' },
        ], state.wsMode, 'set-ws-mode')}
        <span class="dl-tb-sep"></span>
        <span class="lbl">场景（四态）</span>
        ${M.seg([
          { id: 'running', label: '运行中' },
          { id: 'gate', label: '待审批 Gate' },
          { id: 'ci-fail', label: 'CI 红·自修中' },
          { id: 'ready', label: 'Draft MR 就绪' },
        ], state.scene, 'scene')}
        <span class="dl-tb-sep"></span>
        <span class="lbl">Tab</span>
        ${M.seg([
          { id: 'overview', label: 'Overview' },
          { id: 'detail', label: isMulti ? '仓库绑定' : 'Detail' },
          { id: 'gates', label: `Gates` },
          { id: 'evidence', label: 'Evidence' },
          { id: 'mr', label: isMulti ? 'ChangeSet (3)' : 'MR & CI' },
        ], state.tab, 'goto-tab-id')}`;
    },
    action(state, act, ds, host) {
      if (act === 'set-ws-mode') {
        state.wsMode = ds.id;
        if (ds.id === 'multi') {
          if (state.tab === 'detail' || state.tab === 'mr' || state.tab === 'overview' || state.tab === 'evidence') {
            // keep current compatible tab
          } else {
            state.tab = 'overview';
          }
          if (state.scene === 'gate' && state.tab === 'overview') {
            // keep overview even in gate scene when explicitly exploring multi repo
          }
        } else {
          // map labels back to single tab ids are identical
        }
        return true;
      }
      if (act === 'select-repo') {
        state.selectedRepoIdx = Math.max(0, Math.min(REPOS_MULTI.length - 1, Number(ds.idx) || 0));
        return true;
      }
      if (act === 'scene') {
        const keepTab = state.tab;
        const wsMode = state.wsMode;
        const fresh = buildDesktopState(ds.id);
        Object.keys(state).forEach((k) => delete state[k]);
        Object.assign(state, fresh);
        state.wsMode = wsMode || 'single';
        if (ds.id === 'ready' && keepTab === 'mr') state.tab = 'mr';
        else if (keepTab === 'detail' && ds.id !== 'gate') state.tab = 'detail';
        else if (keepTab === 'evidence' && ds.id !== 'gate') state.tab = 'evidence';
        return true;
      }
      if (act === 'goto-tab') {
        state.tab = ds.tab;
        return true;
      }
      if (act === 'goto-tab-id') {
        state.tab = ds.id;
        return true;
      }
      if (act === 'set-filter') {
        state.filter = ds.id;
        return true;
      }
      if (act === 'select-task') {
        // Map visible index back to TASKS index based on current filter
        const filtered = TASKS.filter((t) => {
          if (state.filter === 'attention') return t.st === 'warn' || t.id === 't-feed';
          if (state.filter === 'working') return t.st === 'working';
          return true;
        });
        if (filtered[Number(ds.idx)]) state.selectedRow = TASKS.indexOf(filtered[Number(ds.idx)]);
        return true;
      }
      if (act === 'shot-platform') {
        state.shotPlatform = ds.p;
        return true;
      }
      if (act === 'gate-approve' || act === 'gate-approve-scope' || act === 'gate-reject') {
        const gid = ds.gate;
        const choice = act === 'gate-reject' ? 'reject' : 'approve';
        const noteInput = typeof document !== 'undefined' ? document.querySelector(`[data-note-for="${gid}"]`) : null;
        const note = noteInput ? noteInput.value : state.noteText || '';
        state.resolved[gid] = { choice, note, actor: 'local-user (Tern)', logged: false };
        state.conflictMsg = '';
        return true;
      }
      if (act === 'gate-idem') {
        const r = state.resolved[ds.gate];
        if (r) r.idem = true;
        state.conflictMsg = `已收到重复的同 choice 决议：按 resolveGate 幂等规则直接返回原结果（未重复执行副作用，无 GATE_ALREADY_RESOLVED 报错）。`;
        return true;
      }
      if (act === 'mock-interrupt') {
        state.interrupted = true;
        return true;
      }
      if (act === 'open-diff-mock') {
        host.openMock('native-diff');
        return false;
      }
      if (act === 'open-omp-mock') {
        host.openMock('omp-native');
        return false;
      }
      return false;
    },
    onComposerSend(state, text) {
      state.extraChat.push({
        user: text,
        reply:
          state.scene === 'running'
            ? '已收到你的插话。OmpRpcDriver 返回 SteerAck = injected，这条补充已直接进入当前正在执行的 turn，不会取消重来；后续验收和验证计划已同步更新。'
            : '当前前台任务已结束或在等待审批，我把这条作为新的追问 prompt 发到同一 binding（保留完整会话上下文与 treeHash 现场）。',
      });
      return true;
    },
    render(state) {
      const M = root.WORKSTATION_MK;
      const gates = openGates(state);
      const transcript = renderChatTranscript(state);
      const isMulti = state.wsMode === 'multi';
      const tabItems = [
        { id: 'overview', label: 'Overview' },
        { id: 'detail', label: isMulti ? '仓库绑定' : 'Detail' },
        { id: 'gates', label: 'Gates', count: gates.count },
        { id: 'evidence', label: 'Evidence' },
        { id: 'mr', label: isMulti ? 'ChangeSet (3)' : 'MR & CI' },
      ];
      const paneTitle = isMulti ? 'Mission Control · 多仓模式' : 'Mission Control';

      return `<div class="mk-window sf-region sf-sans" data-mock-root="tern-desktop">
        <div class="mk-win-tabbar">
          <div class="mk-os-lights"><i></i><i></i><i></i></div>
          <div class="mk-win-tab on">${M.ico('message-square', 'ico sm')}<span class="t-label">Feed 下拉刷新与双端验证</span></div>
          <div class="mk-win-tab">${M.ico('terminal', 'ico sm')}<span class="t-label">omp · 原生 TSP pane</span></div>
          <div class="mk-win-tab">${M.ico('activity', 'ico sm')}<span class="t-label">Mission Control</span></div>
          <div class="mk-win-tab" style="cursor:default" data-act="open-diff-mock">${M.ico('git-pull-request', 'ico sm')}<span class="t-label">Review !482</span></div>
          <div style="margin-left:auto;display:flex;gap:4px">${M.iconBtn('panel-left', 'noop', '切换侧栏')}</div>
        </div>
        <div class="mk-win-body">
          <aside class="mk-sidebar">
            <div class="mk-sb-sec"><span>Sessions</span><span>⌘N</span></div>
            <div class="mk-sb-row sel">${M.dot('live')}<span class="lbl">Feed 下拉刷新…</span></div>
            <div class="mk-sb-row">${M.dot('warn')}<span class="lbl">Android 深链修复</span></div>
            <div class="mk-sb-row">${M.dot('ok')}<span class="lbl">设置页骨架屏</span></div>
            <div class="mk-sb-sec" style="margin-top:8px"><span>Hosts</span></div>
            <div class="mk-sb-row">${M.ico('cpu', 'ico sm')}<span class="lbl">本机 Mac（Local）</span></div>
            <div class="mk-sb-row">${M.ico('wifi', 'ico sm')}<span class="lbl">Linux-Runner-02</span><span class="mk-badge-soft ok" style="font-size:10px">online</span></div>
            <div class="mk-sb-bottom">
              <div class="mk-sb-sec" style="padding:0 2px"><span>Agents</span><span class="mk-badge-soft accent">${gates.count ? `${gates.count} 待审批` : '运行中'}</span></div>
              <div class="mk-muted" style="font-size:11.5px;line-height:16px;padding:0 2px">A3 自治 · 预算 $1.86 / $20<br/>所有写操作落 Core 事件账本</div>
            </div>
          </aside>
          <div class="mk-split">
            <section class="mk-pane sf-region sf-sans">
              <div class="mk-pane-head">${M.ico('bot', 'ico sm')}<span class="ttl">omp · Core 托管会话</span><span class="mk-badge-soft accent">workstation-omp</span><span class="mk-muted">ACP Facade</span><span class="sp"></span><span class="mk-muted mk-tabular">ctx 32% · $1.86</span></div>
              <div class="mk-pane-body" data-scroll-key="chat"><div class="mk-chat-pad">${transcript}</div></div>
              ${state.scene === 'running' ? `<div style="padding:0 14px"><div class="mk-working-row">${M.ico('activity', 'ico sm')}<span class="mk-shimmer">omp 正在验证双端矩阵并整理证据…</span><span style="color:var(--t3)">14s</span></div></div>` : ''}
              <div class="mk-composer-wrap">
                <div class="mk-composer">
                  <textarea data-composer="desktop" aria-label="输入补充要求或运行中插话" placeholder="输入补充要求或运行中插话（steer）…（Enter 发送，Shift+Enter 换行）"></textarea>
                  <div class="mk-composer-bar">
                    <button type="button" class="mk-pill-select">Sonnet 4.6 ${M.ico('chevron-down', 'ico sm')}</button>
                    <button type="button" class="mk-pill-select">effort: high</button>
                    <button type="button" class="mk-pill-select">A3 自治 ${M.ico('shield-check', 'ico sm')}</button>
                    <span style="flex:1"></span>
                    <span class="mk-muted" style="font-size:11.5px;margin-right:4px">interrupt 后自动等 settle</span>
                    <button type="button" class="sf-button" data-size="sm" data-variant="primary" data-act="send-chat" title="发送消息" aria-label="发送消息">${M.ico('send', 'ico sm')}</button>
                  </div>
                </div>
              </div>
            </section>
            <section class="mk-pane sf-region sf-sans">
              <div class="mk-pane-head">${M.ico('activity', 'ico sm')}<span class="ttl">${paneTitle}</span><span class="mk-muted">${isMulti ? 'workspaceSet · multi-git' : 'TSX (@stencil-hq/tern) / ui.luau 同源组件'}</span><span class="sp"></span>${M.badge('Core 已连接', 'success')}</div>
              <div class="mk-pane-body" data-scroll-key="mc">
                <div class="mk-mc-wrap">
                  <div class="mk-mc-head">
                    <div><span class="mk-mc-title">任务总览</span> <span class="mk-muted">更新于刚刚 · epoch 1</span></div>
                    <div class="mk-chip-wrap">${M.badge('订阅 seq 1,482', 'neutral')}</div>
                  </div>
                  ${M.tabs(tabItems, state.tab, 'goto-tab-id')}
                  <div class="sf-region sf-sans" data-mc-view style="display:flex;flex-direction:column;gap:12px">${renderMcTab(state)}</div>
                </div>
              </div>
              <div class="mk-statusbar"><span>treeHash e6b2d91</span><span>写者租约 · 本机</span><div class="right"><span>Case 敏感路径已保护</span><span>UTF-8 · LF</span></div></div>
            </section>
          </div>
        </div>
      </div>`;
    },
  });

  // =====================================================================
  // Mockup 2: Native Diff Review + AI Annotations (cx.git:annotate)
  // =====================================================================
  const DIFF_FILES = [
    {
      path: 'Sources/Feed/FeedListView.swift',
      add: 48,
      del: 12,
      hunks: [
        {
          head: '@@ -14,7 +14,12 @@ struct FeedListView: View',
          lines: [
            { t: 'ctx', old: '14', nw: '14', code: 'struct FeedListView: View {' },
            { t: 'ctx', old: '15', nw: '15', code: '    @State private var items: [Quote] = []' },
            { t: 'del', old: '16', nw: '', code: '    @State private var isLoading = false' },
            { t: 'add', old: '', nw: '16', code: '    @State private var isLoading = false' },
            { t: 'add', old: '', nw: '17', code: '    @State private var showSkeleton = true' },
            { t: 'add', old: '', nw: '18', code: '    @State private var refreshTask: Task<Void, Never>?' },
            { t: 'ctx', old: '17', nw: '19', code: '    var body: some View {' },
            { t: 'del', old: '18', nw: '', code: '        List(items) { row($0) }' },
            { t: 'add', old: '', nw: '20', code: '        List {' },
            { t: 'add', old: '', nw: '21', code: '            if showSkeleton {' },
            { t: 'add', old: '', nw: '22', code: '                ForEach(0..<5, id: \\.self) { _ in SkeletonRow() }' },
            { t: 'add', old: '', nw: '23', code: '            } else {' },
            { t: 'add', old: '', nw: '24', code: '                ForEach(items) { row($0) }' },
            { t: 'add', old: '', nw: '25', code: '            }' },
            { t: 'add', old: '', nw: '26', code: '        }' },
            { t: 'add', old: '', nw: '27', code: '        .refreshable {' },
            { t: 'add', old: '', nw: '28', code: '            refreshTask = Task {' },
            { t: 'add', old: '', nw: '29', code: '                await refresh()' },
            { t: 'add', old: '', nw: '30', code: '            }' },
            { t: 'add', old: '', nw: '31', code: '        }' },
            { t: 'ctx', old: '19', nw: '32', code: '    }' },
          ],
          annoAfterLineIndex: 13,
        },
      ],
    },
    {
      path: 'Sources/Feed/PullRefreshController.swift',
      add: 64,
      del: 4,
      hunks: [
        {
          head: '@@ -1,6 +1,34 @@ import Foundation',
          lines: [
            { t: 'ctx', old: '1', nw: '1', code: 'import Foundation' },
            { t: 'add', old: '', nw: '2', code: 'import Observation' },
            { t: 'add', old: '', nw: '3', code: '' },
            { t: 'add', old: '', nw: '4', code: '@MainActor' },
            { t: 'add', old: '', nw: '5', code: '@Observable final class PullRefreshController {' },
            { t: 'add', old: '', nw: '6', code: '    private(set) var phase: Phase = .idle' },
            { t: 'add', old: '', nw: '7', code: '    private let client: QuoteClient' },
            { t: 'add', old: '', nw: '8', code: '' },
            { t: 'add', old: '', nw: '9', code: '    func pullToRefresh() async throws -> [Quote] {' },
            { t: 'add', old: '', nw: '10', code: '        phase = .refreshing' },
            { t: 'add', old: '', nw: '11', code: '        defer { phase = .idle }' },
            { t: 'add', old: '', nw: '12', code: '        return try await client.latestFeed()' },
            { t: 'add', old: '', nw: '13', code: '    }' },
            { t: 'add', old: '', nw: '14', code: '}' },
          ],
          annoAfterLineIndex: 10,
        },
      ],
    },
    {
      path: 'Tests/FeedTests/FeedRefreshTests.swift',
      add: 38,
      del: 0,
      protectedPath: true,
      hunks: [
        {
          head: '@@ -0,0 +1,14 @@ import XCTest',
          lines: [
            { t: 'add', old: '', nw: '1', code: 'final class FeedRefreshTests: XCTestCase {' },
            { t: 'add', old: '', nw: '2', code: '    func testPullToRefreshUpdatesQuotes() async throws {' },
            { t: 'add', old: '', nw: '3', code: '        let mock = MockQuoteClient(fixedCount: 18)' },
            { t: 'add', old: '', nw: '4', code: '        let controller = PullRefreshController(client: mock)' },
            { t: 'add', old: '', nw: '5', code: '        let out = try await controller.pullToRefresh()' },
            { t: 'add', old: '', nw: '6', code: '        XCTAssertEqual(out.count, 18)' },
            { t: 'add', old: '', nw: '7', code: '    }' },
            { t: 'add', old: '', nw: '8', code: '}' },
          ],
        },
      ],
    },
  ];

  function codeHtml(line) {
    return root.WORKSTATION_MK.esc(line).replace(/(&quot;.*?&quot;)/g, '<span class="tk-s">$1</span>');
  }

  function renderAnnotation(state, fileIdx, idx) {
    const M = root.WORKSTATION_MK;
    if (state.dismissed) {
      return `<div class="mk-anno outdated"><div class="mk-anno-head"><span class="mk-badge-soft">已忽略</span><span>你忽略了这条并发隔离建议</span><span style="margin-left:auto">${btn('撤销忽略', 'anno-restore', { variant: 'quiet' })}</span></div></div>`;
    }
    if (idx === 0) {
      const replies = (state.replies || []).map((r) => `<div class="mk-muted" style="margin-top:4px"><strong style="color:var(--t1)">你：</strong>${M.esc(r)}</div>`).join('');
      const replyBox = state.replyOpen
        ? `<div class="mk-anno-reply"><input aria-label="输入批注回复" placeholder="输入回复（作为 ACP prompt 或 MR discussion 回复）" data-anno-input="1" value="${M.esc(state.replyDraft || '')}"/><button type="button" class="sf-button" data-size="sm" data-variant="primary" data-act="anno-send-reply">发送回复</button></div>`
        : '';
      if (state.dispatched) {
        return `<div class="mk-anno"><div class="mk-anno-head"><span class="mk-avatar">${M.ico('bot', 'ico sm')}</span><span class="mk-anno-author">Reviewer（只读子代理）</span>${M.badge('已派发修复', 'pending')}<span>基于 treeHash e6b2d91 · 第 28 行</span><span style="margin-left:auto" class="mk-muted">2 分钟前</span></div><div class="mk-anno-body">此批注已转为 WorkUnit <strong>#wu-fix-04</strong> 派给 omp Writer 在隔离 worktree 处理，完成后会生成新 treeHash 并触发回归验证。<div class="mk-muted" style="margin-top:4px">关联会话已在左侧/主工作台打开：task/wu-fix-04 · 不会修改 protectedPaths</div></div></div>`;
      }
      return `<div class="mk-anno">
        <div class="mk-anno-head"><span class="mk-avatar">${M.ico('bot', 'ico sm')}</span><span class="mk-anno-author">Reviewer（只读子代理）</span>${M.badge('并发隔离', 'warning')}<span>基于当前 treeHash e6b2d91 · position.head_sha 匹配</span><span style="margin-left:auto" class="mk-muted">2 分钟前</span></div>
        <div class="mk-anno-body">这里在 <code>.refreshable</code> 闭包里再包一层未受管的 <code>Task</code>：视图销毁后 refreshTask 仍可能继续写入 <code>items</code>。建议直接 <code>await refresh()</code>（.refreshable 自身已管理生命周期与取消），或存储句柄并在 <code>.onDisappear</code> 中 cancel。已通过 anti-cheat 确认不触及 protectedPaths。
        ${replies}</div>
        <div class="mk-anno-actions">
          ${btn('派修给 omp', 'anno-dispatch', { variant: 'primary', icon: 'send' })}
          ${btn('回复', 'anno-toggle-reply', { variant: 'quiet' })}
          ${btn('忽略', 'anno-dismiss', { variant: 'quiet' })}
        </div>
        ${replyBox}
      </div>`;
    }
    // Outdated annotation
    if (state.outdatedClosed) {
      return `<div class="mk-anno outdated" style="padding-top:5px;padding-bottom:5px"><div class="mk-anno-head" style="margin:0"><span class="mk-badge-soft">已关闭过期批注</span><span>原基于 a91f4c2 的临时变量命名建议</span><span style="margin-left:auto">${btn('重新显示', 'anno-outdated-restore', { variant: 'quiet' })}</span></div></div>`;
    }
    return `<div class="mk-anno outdated">
      <div class="mk-anno-head"><span class="mk-badge-soft">outdated</span><span class="mk-anno-author" style="color:var(--t2)">GitLab 用户批注（同步自 discussion）</span>${M.badge('位置已过期', 'warning')}<span>position.head_sha = a91f4c2 ≠ 当前 9f3a71c</span></div>
      <div class="mk-anno-body">原批注：“这个临时变量 <code>tmpQuotes</code> 名字可以更语义化”。由于后续提交已删除该行代码，按 position 校验规则<strong>不贴到当前行号</strong>，只归入文件批注列表防止误导。</div>
      <div class="mk-anno-actions">${btn('关闭批注', 'anno-outdated-close', { variant: 'quiet' })}</div>
    </div>`;
  }

  globalThis.WORKSTATION_MOCKUPS.push({
    id: 'native-diff',
    title: 'Tern 原生 Diff Review 与 AI 批注联动',
    shortTitle: '原生 Diff 批注联动',
    group: 'mock',
    badge: 'Review 设计稿',
    lead: '复用 Tern 原生 Git/Review diff 界面和 cx.git:annotate 行内批注能力（不自己重造 diff 编辑器）。演示 Inline / Split 切换、有效批注一键派修给 Writer、回复讨论，以及严格按 position.head_sha 判定的 outdated 批注（不错位贴行）。',
    badges: ['cx.git:annotate 原生批注', 'outdated 不错位贴行', '点击批注派修闭环'],
    nativeWidth: 1380,
    nativeHeight: 860,
    notes: [
      ['对应实现', 'clients/tern-plugin/window/annotate.luau + window.luau 监听 annotation click（M2-PLG-03 / M2-PLG-05），MR 侧映射见 M4-GLB-04'],
      ['数据守卫', 'annotate.luau 限制 ≤256 条、title ≤200 字符、text ≤2048 字节、行号正整数、repo+source 守卫'],
      ['交互试试', '切换 Inline/Split；点「派修给 omp」看批注转为 WorkUnit；点「回复」发消息；点下方 outdated 批注的关闭/恢复'],
    ],
    createState(params = {}) {
      return { fileIdx: Number(params.file || 0), mode: params.mode || 'inline', onlyOpen: false, dispatched: false, dismissed: false, replyOpen: false, replyDraft: '', replies: [], outdatedClosed: false };
    },
    renderToolbar(state) {
      const M = root.WORKSTATION_MK;
      return `<span class="lbl">Diff 模式</span>${M.seg([{ id: 'inline', label: 'Inline 单列' }, { id: 'split', label: 'Split 双栏对比' }], state.mode, 'diff-mode')}
        <span class="dl-tb-sep"></span>
        ${btn(state.onlyOpen ? '✓ 只看未处理批注（已开启）' : '只看未处理批注', 'toggle-only-open', { variant: state.onlyOpen ? 'primary' : 'quiet' })}`;
    },
    action(state, act, ds) {
      if (act === 'diff-mode') {
        state.mode = ds.id;
        return true;
      }
      if (act === 'toggle-only-open') {
        state.onlyOpen = !state.onlyOpen;
        return true;
      }
      if (act === 'select-file') {
        state.fileIdx = Number(ds.idx);
        return true;
      }
      if (act === 'anno-dispatch') {
        state.dispatched = true;
        return true;
      }
      if (act === 'anno-dismiss') {
        state.dismissed = true;
        return true;
      }
      if (act === 'anno-restore') {
        state.dismissed = false;
        return true;
      }
      if (act === 'anno-toggle-reply') {
        state.replyOpen = !state.replyOpen;
        return true;
      }
      if (act === 'anno-send-reply') {
        const input = typeof document !== 'undefined' ? document.querySelector('[data-anno-input]') : null;
        const val = (input ? input.value : state.replyDraft || '').trim();
        if (val) {
          state.replies.push(val);
          state.replyOpen = false;
          state.replyDraft = '';
        }
        return true;
      }
      if (act === 'anno-outdated-close') {
        state.outdatedClosed = true;
        return true;
      }
      if (act === 'anno-outdated-restore') {
        state.outdatedClosed = false;
        return true;
      }
      return false;
    },
    render(state) {
      const M = root.WORKSTATION_MK;
      const f = DIFF_FILES[state.fileIdx] || DIFF_FILES[0];
      const hunk = f.hunks[0];
      const renderRow = (ln) => {
        const cls = ln.t === 'add' ? 'add' : ln.t === 'del' ? 'del' : 'ctx';
        const pm = ln.t === 'add' ? '+' : ln.t === 'del' ? '−' : '';
        return `<div class="mk-d-row ${cls}"><span class="g">${ln.old}</span><span class="g">${ln.nw}</span><span class="pm">${pm}</span><span class="c">${codeHtml(ln.code) || ' '}</span></div>`;
      };

      let codeArea = '';
      if (state.mode === 'inline') {
        let rowsHtml = '';
        hunk.lines.forEach((ln, i) => {
          rowsHtml += renderRow(ln);
          if (i === hunk.annoAfterLineIndex) {
            rowsHtml += renderAnnotation(state, state.fileIdx, 0);
            rowsHtml += renderAnnotation(state, state.fileIdx, 1);
          }
        });
        codeArea = `<div class="mk-diff-hunk">${M.esc(hunk.head)}</div>${rowsHtml}`;
      } else {
        const leftLines = [];
        const rightLines = [];
        for (const ln of hunk.lines) {
          if (ln.t === 'ctx') {
            leftLines.push({ g: ln.old, c: ln.code, t: 'ctx' });
            rightLines.push({ g: ln.nw, c: ln.code, t: 'ctx' });
          } else if (ln.t === 'del') {
            leftLines.push({ g: ln.old, c: ln.code, t: 'del' });
          } else {
            rightLines.push({ g: ln.nw, c: ln.code, t: 'add' });
          }
        }
        const len = Math.max(leftLines.length, rightLines.length);
        const buildCol = (arr, isLeft) => {
          let out = '';
          for (let i = 0; i < len; i++) {
            const x = arr[i];
            if (!x) {
              out += `<div class="mk-sline" style="background:var(--fill-1)"><span class="g"></span><span class="c"> </span></div>`;
              continue;
            }
            const bg = x.t === 'add' ? 'background:var(--ok-tint)' : x.t === 'del' ? 'background:var(--bad-tint)' : '';
            out += `<div class="mk-sline" style="${bg}"><span class="g">${x.g}</span><span class="c">${codeHtml(x.c) || ' '}</span></div>`;
            if (isLeft && i === Math.min(10, len - 1)) {
              out += `<div style="font:500 11px var(--sans);background:var(--bg-4);padding:2px 8px;color:var(--warn-ink)">← 批注位置（新旧行位置严格校验后映射）</div>`;
            }
          }
          return out;
        };
        codeArea = `<div class="mk-diff-hunk">${M.esc(hunk.head)}</div><div class="mk-split-diff"><div class="mk-split-col">${buildCol(leftLines, true)}</div><div class="mk-split-col">${buildCol(rightLines, false)}</div></div><div style="border-top:1px solid var(--l2)">${renderAnnotation(state, state.fileIdx, 0)}${renderAnnotation(state, state.fileIdx, 1)}</div>`;
      }

      const fileTree = DIFF_FILES.map((df, i) => {
        const sel = i === state.fileIdx ? 'sel' : '';
        return `<div class="mk-ft-row ${sel}" data-act="select-file" data-idx="${i}" role="button" tabindex="0">${M.ico('file-diff', 'ico sm')}<span class="mk-ft-name">${M.esc(df.path.split('/').pop())}</span><span class="mk-ft-stat"><span class="mk-tone-ok">+${df.add}</span> <span class="mk-tone-bad">−${df.del}</span></span></div>`;
      }).join('');

      const totalAdd = DIFF_FILES.reduce((a, f) => a + f.add, 0);
      const totalDel = DIFF_FILES.reduce((a, f) => a + f.del, 0);
      return `<div class="mk-diff-window sf-region sf-sans" data-mock-root="native-diff">
        <div class="mk-pane-head" style="height:40px;padding:0 14px">
          ${M.ico('git-pull-request', 'ico sm')}<span class="ttl">Review !482 · Draft: feat(feed): 下拉刷新与骨架屏</span>
          <span class="mk-badge-soft">${DIFF_FILES.length} files changed</span><span class="mk-tabular mk-muted">+${totalAdd} −${totalDel}</span>
          <span style="flex:1"></span>
          ${M.badge('headSha 9f3a71c', 'neutral')} ${M.badge('CI 绿', 'success')}
          ${btn('派全部未处理批注给 Writer', 'anno-dispatch', { variant: 'primary', extra: state.dispatched ? 'disabled' : '' })}
        </div>
        <div class="mk-diff-body">
          <aside class="mk-file-tree">
            <div class="mk-sb-sec" style="padding-top:2px"><span>Files changed</span><span>${DIFF_FILES.length}</span></div>
            ${fileTree}
            <div style="margin:14px 8px 4px;padding-top:10px;border-top:1px solid var(--l1)" class="mk-muted">
              <div style="font-size:11.5px;font-weight:600;color:var(--t2);margin-bottom:6px">批注图例</div>
              <div style="font-size:11.5px;line-height:18px">· 实底批注：position 与当前 head 匹配，可派修<br/>· outdated 灰底：head_sha 不一致，仅列表归档<br/>· protectedPaths：anti-cheat 禁改测试文件</div>
            </div>
          </aside>
          <div class="mk-diff-main" data-scroll-key="diff">
            <div class="mk-diff-file-head">${M.ico('file-diff', 'ico sm')}<span class="mk-tabular">${M.esc(f.path)}</span>${f.protectedPath ? M.badge('protectedPath · 只读保护', 'warning') : ''}<span style="flex:1"></span><span class="mk-muted" style="font-size:12px">split view · 行内 AI 批注来自 Core review_findings</span></div>
            ${codeArea}
          </div>
        </div>
      </div>`;
    },
  });
})(globalThis);
