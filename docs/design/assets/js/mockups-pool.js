// Mockup: Directory Pool & Parallel Mutex Console (FutuClient1..N + dedicated AI pool slots).
// Uses Tern native sf-* classes via WORKSTATION_MK (single-line table cells per Tern .sf-tbl-c contract).
// Prototype embedded state — never touches real directories.
(function (root) {
  const M = () => root.WORKSTATION_MK;

  const INITIAL_SLOTS = [
    {
      id: 'slot-a1', name: 'FutuPool/A1', path: '/Users/tbd/Git/FutuPool/A1', ownership: 'dedicated', pool: 'FutuPool 专用池',
      state: 'available', enabled: true, drainAfterRelease: false, fencing: 12, leaseId: '', ownerTask: '', taskId: '',
      branch: 'detached @ master-base', baseSha: 'b71c0e4', treeHash: '4ad91f2', baseTreeHash: '4ad91f2',
      dirtyNote: '基线干净 · 可立即申领', modules: 'kmp · android/trader · ios', cache: 'Pods / build 热缓存',
      quarantineReason: '', bundleSha: '', patchSha: '',
    },
    {
      id: 'slot-a2', name: 'FutuPool/A2', path: '/Users/tbd/Git/FutuPool/A2', ownership: 'dedicated', pool: 'FutuPool 专用池',
      state: 'available', enabled: true, drainAfterRelease: false, fencing: 9, leaseId: '', ownerTask: '', taskId: '',
      branch: 'detached @ master-base', baseSha: 'b71c0e4', treeHash: '4ad91f2', baseTreeHash: '4ad91f2',
      dirtyNote: '基线干净 · 可立即申领', modules: 'kmp · android/trader', cache: 'Pods / build 热缓存',
      quarantineReason: '', bundleSha: '', patchSha: '',
    },
    {
      id: 'slot-a3', name: 'FutuPool/A3', path: '/Users/tbd/Git/FutuPool/A3', ownership: 'dedicated', pool: 'FutuPool 专用池',
      state: 'active', enabled: true, drainAfterRelease: false, fencing: 15, leaseId: 'lease-8f31', ownerTask: '设置页骨架屏补全', taskId: 'task-skel',
      branch: 'workstation/settings-sk-77aa', baseSha: 'b71c0e4', treeHash: '91c0d77', baseTreeHash: '4ad91f2',
      dirtyNote: '12 文件已改 · 含本地未 push commit', modules: 'kmp · ios', cache: 'Pods / build 热缓存',
      quarantineReason: '', bundleSha: '', patchSha: '',
    },
    { id: 'slot-fc1', name: 'FutuClient1', path: '/Users/tbd/Git/FutuClient1', ownership: 'borrowed', pool: '用户现有目录', state: 'admission_pending', enabled: false, drainAfterRelease: false, fencing: 0, leaseId: '', ownerTask: '', taskId: '', branch: 'feature/2026/2611_3/wernershao_split_kmp_framework_merge', baseSha: '5e21a90', treeHash: '77a10c3', baseTreeHash: '', dirtyNote: '未提交 build-logic 修改 · 人工专用', modules: '用户现场', cache: '用户热缓存', quarantineReason: '', bundleSha: '', patchSha: '' },
    { id: 'slot-fc2', name: 'FutuClient2', path: '/Users/tbd/Git/FutuClient2', ownership: 'borrowed', pool: '用户现有目录', state: 'admission_pending', enabled: false, drainAfterRelease: false, fencing: 0, leaseId: '', ownerTask: '', taskId: '', branch: 'feature/2027/2701_1/wernershao_airstar_force_gc', baseSha: '1f93b22', treeHash: '2c81e40', baseTreeHash: '', dirtyNote: '用户活跃分支 · 默认未准入', modules: '用户现场', cache: '用户热缓存', quarantineReason: '', bundleSha: '', patchSha: '' },
    { id: 'slot-fc3', name: 'FutuClient3', path: '/Users/tbd/Git/FutuClient3', ownership: 'borrowed', pool: '用户现有目录', state: 'admission_pending', enabled: false, drainAfterRelease: false, fencing: 0, leaseId: '', ownerTask: '', taskId: '', branch: 'feature/2026/2610_1/wernershao_xcode_gen', baseSha: '8d04c17', treeHash: '6b19f88', baseTreeHash: '', dirtyNote: '用户目录 · 默认未准入', modules: '用户现场', cache: '用户热缓存', quarantineReason: '', bundleSha: '', patchSha: '' },
    { id: 'slot-fc4', name: 'FutuClient4', path: '/Users/tbd/Git/FutuClient4', ownership: 'borrowed', pool: '用户现有目录', state: 'admission_pending', enabled: false, drainAfterRelease: false, fencing: 0, leaseId: '', ownerTask: '', taskId: '', branch: 'feature/2027/2701_1/wernershao_research_duo_glass_tab_bar', baseSha: 'c3a771e', treeHash: '10fe2b9', baseTreeHash: '', dirtyNote: '用户目录 · 默认未准入', modules: '用户现场', cache: '用户热缓存', quarantineReason: '', bundleSha: '', patchSha: '' },
    { id: 'slot-fc5', name: 'FutuClient5', path: '/Users/tbd/Git/FutuClient5', ownership: 'borrowed', pool: '用户现有目录', state: 'admission_pending', enabled: false, drainAfterRelease: false, fencing: 0, leaseId: '', ownerTask: '', taskId: '', branch: 'feature/2027/2701_1/wernershao_split_kmp_framework', baseSha: '44d09a1', treeHash: '83b5d01', baseTreeHash: '', dirtyNote: '用户目录 · 默认未准入', modules: '用户现场', cache: '用户热缓存', quarantineReason: '', bundleSha: '', patchSha: '' },
    { id: 'slot-fc6', name: 'FutuClient6', path: '/Users/tbd/Git/FutuClient6', ownership: 'borrowed', pool: '用户现有目录', state: 'admission_pending', enabled: false, drainAfterRelease: false, fencing: 0, leaseId: '', ownerTask: '', taskId: '', branch: 'release/2026/2612_4', baseSha: '6e50f38', treeHash: '39a04cc', baseTreeHash: '', dirtyNote: '用户 release 分支 · 默认未准入', modules: '用户现场', cache: '用户热缓存', quarantineReason: '', bundleSha: '', patchSha: '' },
  ];

  const POOL_TASKS = [
    { id: 't-feed-a', title: 'Feed 报价流刷新', slug: 'feed-refresh-a1b2', branch: 'workstation/feed-refresh-a1b2', label: 'Feed 报价流刷新（甲）' },
    { id: 't-dl-b', title: 'Android 深链修复', slug: 'dl-fix-b2c3d', branch: 'workstation/dl-fix-b2c3d', label: 'Android 深链修复（乙）' },
    { id: 't-push-c', title: '推送权限引导', slug: 'push-perm-c3d4', branch: 'workstation/push-perm-c3d4', label: '推送权限引导（丙）' },
  ];

  function stateBadge(W, st) {
    switch (st) {
      case 'available': return W.badge('available', 'success');
      case 'reserved': return W.badge('reserved', 'info');
      case 'active': return W.badge('active', 'pending');
      case 'releasing': return W.badge('releasing', 'info');
      case 'quarantined': return W.badge('quarantined', 'error');
      case 'disabled': return W.badge('disabled', 'neutral');
      case 'admission_pending': return W.badge('admission_pending', 'warning');
      default: return W.badge(st, 'neutral');
    }
  }

  function stateLabelZh(st) {
    return ({ available: '空闲可用', active: '占用中', releasing: '两阶段释放中', quarantined: '已隔离', admission_pending: '待准入保护', disabled: '停用/归还人', reserved: '申领中' })[st] || st;
  }

  function canAllocate(s, allowBorrowed) {
    if (s.state !== 'available' || !s.enabled || s.drainAfterRelease) return false;
    if (s.ownership === 'borrowed' && !allowBorrowed) return false;
    return true;
  }

  function filterSlots(state) {
    const tab = state.tab;
    return state.slots.filter((s) => {
      if (tab === 'dedicated') return s.ownership === 'dedicated';
      if (tab === 'borrowed') return s.ownership === 'borrowed';
      if (tab === 'quarantined') return s.state === 'quarantined';
      return true;
    });
  }

  function makeInitialState(params) {
    return {
      tab: params && params.tab ? params.tab : 'all',
      selectedId: params && params.slotId ? params.slotId : 'slot-fc1',
      allowBorrowed: false,
      slots: JSON.parse(JSON.stringify(INITIAL_SLOTS)),
      queue: [],
      outcome: {
        tone: 'info',
        title: '当前 2 个专用槽位空闲、1 个占用中；FutuClient1..6 全部未准入保护（分配数 0）',
        detail: '点工具栏「模拟 3 个并发任务申领」：只有 2 个空闲专用槽位会分给任务，第 3 个排队（pool_exhausted），绝不抢 FutuClient1。',
      },
      events: [
        { t: '14:31:40', kind: 'ok', text: 'admit：准入专用槽位 A1/A2/A3（A3 随后被设置页骨架屏任务占用）；FutuClient1..6 保持未准入保护' },
        { t: '14:31:02', kind: 'info', text: 'importPool 导入 FutuPool/A1..A3（dedicated）与 FutuClient1..6（borrowed）：默认全部 admission_pending' },
      ],
    };
  }

  function pushEvent(state, kind, text) {
    state.events.unshift({ t: `14:32:${String(state.events.length % 60).padStart(2, '0')}`, kind, text });
    if (state.events.length > 10) state.events.length = 10;
  }

  function assignSlot(state, slot, task) {
    slot.state = 'active';
    slot.enabled = true;
    slot.fencing += 1;
    slot.leaseId = `lease-pool-${slot.fencing}`;
    slot.ownerTask = task.label;
    slot.taskId = task.id;
    slot.branch = task.branch;
    slot.treeHash = slot.baseTreeHash;
    slot.dirtyNote = '已对齐基线，尚无代码改动';
    slot.bundleSha = '';
    slot.patchSha = '';
    pushEvent(state, 'accent', `申领 ${slot.name} → ${task.label}（CAS available→active · fencing=${slot.fencing} · dir-slot+宿主锁持有）`);
  }

  function tryDispatchQueued(state) {
    const dispatched = [];
    for (const q of state.queue.slice()) {
      const target = state.slots.find((s) => canAllocate(s, state.allowBorrowed));
      if (!target) break;
      const task = POOL_TASKS.find((t) => t.id === q.taskId) || { id: q.taskId, title: q.title, label: q.title, branch: 'workstation/' + q.taskId };
      assignSlot(state, target, task);
      state.queue = state.queue.filter((x) => x.taskId !== q.taskId);
      dispatched.push({ q, target });
    }
    return dispatched;
  }

  function doConcurrentDispatch(state) {
    const runningIds = new Set(state.slots.filter((s) => s.state === 'active' || s.state === 'releasing' || s.state === 'reserved').map((s) => s.taskId));
    const queuedIds = new Set(state.queue.map((q) => q.taskId));
    const alreadyActive = POOL_TASKS.filter((t) => runningIds.has(t.id));
    const alreadyQueued = POOL_TASKS.filter((t) => queuedIds.has(t.id));
    const newcomers = POOL_TASKS.filter((t) => !runningIds.has(t.id) && !queuedIds.has(t.id));

    const freeDedicated = state.slots.filter((s) => s.ownership === 'dedicated' && canAllocate(s, false));
    const freeBorrowed = state.allowBorrowed ? state.slots.filter((s) => s.ownership === 'borrowed' && canAllocate(s, true)) : [];
    const candidates = freeDedicated.concat(freeBorrowed);

    let assignedNow = 0;
    const assignedNames = [];
    let queuedNow = 0;
    for (let i = 0; i < newcomers.length; i++) {
      const slot = candidates[i];
      const task = newcomers[i];
      if (slot) {
        assignSlot(state, slot, task);
        assignedNow++;
        assignedNames.push(`${task.label}→${slot.name}`);
      } else {
        state.queue.push({ taskId: task.id, title: task.label, reason: 'WORKTREE_BUSY · pool_exhausted' });
        queuedNow++;
        pushEvent(state, 'warn', `排队不抢目录：${task.label} 无空闲专用槽位 → 入队等待（pool_exhausted）；未准入用户目录分配数=0`);
      }
    }

    const stillProtected = state.slots.filter((s) => s.ownership === 'borrowed' && s.state === 'admission_pending').length;
    if (!newcomers.length) {
      state.outcome = {
        tone: 'info',
        title: `无新任务可派发：${alreadyActive.length} 个已在运行、${alreadyQueued.length} 个已在队列（未重复入队、未重复分配）`,
        detail: `所有 borrowed 用户目录中仍有 ${stillProtected} 个处于未准入保护；槽位互斥状态不受重复点击影响。点「重置演示」可重玩初始 3 并发场景。`,
      };
      return;
    }

    const extraNotes = [];
    if (alreadyActive.length) extraNotes.push(`${alreadyActive.map((t) => t.label).join('、')} 原本已在运行`);
    if (alreadyQueued.length) extraNotes.push(`${alreadyQueued.map((t) => t.label).join('、')} 原本已在队列`);

    if (assignedNow > 0 && (queuedNow > 0 || state.queue.length > 0)) {
      state.outcome = {
        tone: 'warning',
        title: `本次新分配 ${assignedNow} 个任务（${assignedNames.join('、')}），新排队 ${queuedNow} 个；当前队列共 ${state.queue.length} 个任务`,
        detail: `FutuClient1 等 ${stillProtected} 个未准入用户目录保持原分支与未提交现场、分配数=0。点「① 开始两阶段释放」再点「② 健康门禁并归还」可观察归还槽位自动唤醒排队任务。${extraNotes.length ? '（' + extraNotes.join('；') + '）' : ''}`,
      };
    } else if (queuedNow === 0) {
      state.outcome = {
        tone: 'success',
        title: `本次新分配 ${assignedNow} 个任务，全部领到池槽位（未触发用户目录回退）`,
        detail: state.allowBorrowed ? '允许借用已开启：超额任务也只使用“已人工 admit 且 available”的 borrowed 槽位，未准入的 FutuClient1 依然受保护。' : '全部来自空闲 dedicated 专用槽位，未触碰任何 borrowed 用户目录。',
      };
    } else {
      state.outcome = {
        tone: 'warning',
        title: `当前无空闲可分配槽位，本次新排队 ${queuedNow} 个任务（队列共 ${state.queue.length} 个，pool_exhausted）`,
        detail: '宁可排队也不抢未准入用户目录，也不复用 active/releasing/quarantined 槽位。槽位归还后队列按 FIFO 自动唤醒。',
      };
    }
  }

  function renderBody(state) {
    const W = M();
    const filtered = filterSlots(state);
    const selected = state.slots.find((s) => s.id === state.selectedId) || filtered[0] || state.slots[0];

    const availDedicated = state.slots.filter((s) => s.ownership === 'dedicated' && canAllocate(s, false)).length;
    const busyCount = state.slots.filter((s) => s.state === 'active' || s.state === 'reserved' || s.state === 'releasing').length;
    const pendingUser = state.slots.filter((s) => s.ownership === 'borrowed' && s.state === 'admission_pending').length;

    const rows = filtered.map((s) => {
      const dotCls = s.state === 'available' ? 'ok' : s.state === 'active' ? '' : s.state === 'quarantined' ? 'bad' : 'warn';
      const nameCell = W.html(`<span class="mk-cell-row" title="${W.esc(s.path)}">${W.dot(dotCls)}<span style="font-weight:600;color:var(--t1)">${W.esc(s.name)}</span></span>`);
      const ownCell = W.html(s.ownership === 'dedicated' ? W.soft('专用 dedicated', 'accent') : W.soft('用户 borrowed', 'warn'));
      const stInner = stateBadge(W, s.state) + (s.drainAfterRelease ? ` ${W.soft('drain', 'warn')}` : '');
      const stCell = W.html(`<span class="mk-cell-row" style="gap:4px">${stInner}</span>`);

      const who = s.ownerTask || (s.state === 'admission_pending' ? s.dirtyNote : s.state === 'releasing' ? '正在备份/还原（他人不可领）' : s.dirtyNote);
      const branchTitle = `${s.path} · ${s.branch} · ${who}`;
      const branchCell = W.html(`<span title="${W.esc(branchTitle)}"><span style="color:var(--t1)">${W.esc(s.branch)}</span><span class="mk-muted"> · ${W.esc(who)}</span></span>`);

      const cacheShort = s.state === 'admission_pending' ? '用户缓存' : '热缓存保留';
      const fenceCell = W.html(`<span class="mk-tabular">#${s.fencing}</span><span class="mk-muted"> · ${W.esc(cacheShort)}</span>`);

      let opHtml = `<span class="mk-muted" style="font-size:11.5px">${s.state === 'available' ? '可申领' : '—'}</span>`;
      if (s.state === 'admission_pending') opHtml = W.btn('admit', 'pool-admit', { extra: `data-id="${s.id}"` });
      else if (s.state === 'active' && !s.drainAfterRelease) opHtml = W.btn('drain', 'pool-drain', { extra: `data-id="${s.id}"` });
      else if (s.state === 'quarantined') opHtml = W.btn('对账', 'pool-reconcile', { variant: 'primary', extra: `data-id="${s.id}"` });
      else if (s.state === 'disabled') opHtml = W.btn('准入', 'pool-admit', { extra: `data-id="${s.id}"` });

      return [nameCell, ownCell, stCell, branchCell, fenceCell, W.html(opHtml)];
    });

    const tbl = W.table({
      widths: ['128px', '104px', '152px', '1fr', '118px', '78px'],
      headers: ['槽位', '归属', '状态（DB 枚举）', '分支 · 占用者 / 现场说明', 'fencing · 缓存', '操作'],
      rows,
      selectedIdx: selected ? filtered.findIndex((x) => x.id === selected.id) : -1,
      act: 'pool-select',
    });

    const kvShortPath = selected ? selected.path.replace('/Users/tbd/Git/', '~/Git/') : '';
    const detailRows = selected
      ? [
          ['canonicalPath', kvShortPath],
          ['状态 / enabled', `${stateLabelZh(selected.state)}（${selected.state}）· enabled=${selected.enabled ? '1' : '0'}`],
          ['归属 / drain', `${selected.ownership} · drainAfterRelease=${selected.drainAfterRelease ? '1' : '0'}`],
          ['fencing / lease', `f=${selected.fencing}${selected.leaseId ? ' · ' + selected.leaseId.replace('lease-', '') : ' · 无持有租约'}`],
          ['HEAD / 分支', `${selected.baseSha} · ${selected.branch.length > 24 ? selected.branch.slice(0, 22) + '…' : selected.branch}`],
          [
            'treeHash',
            selected.baseTreeHash
              ? selected.treeHash === selected.baseTreeHash
                ? W.badge('与基线一致 ' + selected.treeHash, 'success')
                : W.badge('偏离基线 ' + selected.treeHash, 'warning')
              : W.badge('未建立池基线', 'neutral'),
          ],
          ['CAS 备份', selected.bundleSha ? `bundle ${selected.bundleSha} · patch ${selected.patchSha}` : '本周期无（释放时写入）'],
        ]
      : [];

    let detailActions = '';
    if (selected) {
      const list = [];
      if (selected.state === 'active') list.push(W.btn('两阶段释放①（备份）', 'pool-release-one', { variant: 'primary', extra: `data-id="${selected.id}"` }));
      if (selected.state === 'active') list.push(W.btn('隔离演示', 'pool-quarantine-slot', { variant: 'quiet', extra: `data-id="${selected.id}"` }));
      if (selected.state === 'releasing') list.push(W.btn('健康门禁并归还②', 'pool-finish-release', { variant: 'primary' }));
      if (selected.state === 'quarantined') {
        list.push(W.btn('对账恢复', 'pool-reconcile', { variant: 'primary', extra: `data-id="${selected.id}"` }));
        list.push(W.btn('留现场', 'pool-retain', { variant: 'quiet', extra: `data-id="${selected.id}"` }));
      }
      if (list.length) detailActions = `<div style="display:flex;gap:6px;flex-wrap:wrap;margin-top:8px">${list.join('')}</div>`;
    }

    const quarantineLine = selected && selected.state === 'quarantined'
      ? `<div style="margin-top:6px;font-size:11.5px;line-height:16px;color:var(--bad-ink, var(--t2))">${W.ico('alert-triangle', 'ico sm')} ${W.esc(selected.quarantineReason || 'cleanup_health_check_failed')}</div>`
      : '';

    const eventList = `<div style="margin-top:2px">${state.events
      .slice(0, 5)
      .map(
        (e) =>
          `<div title="${W.esc(e.text)}" style="display:flex;align-items:center;gap:6px;height:24px;overflow:hidden;white-space:nowrap;border-bottom:1px solid var(--l1);font-size:11.5px;color:var(--t2)"><span class="mk-muted mk-tabular" style="flex:none">${W.esc(e.t)}</span>${e.kind === 'warn' ? W.soft('互斥', 'warn') : e.kind === 'ok' ? W.soft('完成', 'ok') : W.soft('账本', 'accent')}<span style="overflow:hidden;text-overflow:ellipsis">${W.esc(e.text)}</span></div>`
      )
      .join('')}</div>`;

    const outcomeBox = `<div style="margin:8px 0 10px;padding:8px 10px;border-radius:8px;background:var(--bg-3);border:1px solid var(--l1)">
      <div style="display:flex;align-items:center;gap:6px;font-weight:600;color:var(--t1);font-size:12px;line-height:18px">${W.ico(state.outcome.tone === 'warning' ? 'shield' : state.outcome.tone === 'success' ? 'check-circle' : 'info', 'ico sm')}<span>${W.esc(state.outcome.title)}</span></div>
      <div class="mk-muted" style="font-size:11.5px;line-height:17px;margin-top:2px">${W.esc(state.outcome.detail)}</div>
    </div>`;

    const projectStrip = `<div style="display:flex;gap:8px;margin-bottom:10px;flex-wrap:wrap">
      ${[
        ['FutuClient 主工程', 'directory-pool · ftc'],
        ['Tern 插件（单仓）', 'worktree'],
        ['KMP 基础库（多仓）', 'multi-worktree'],
        ['Legacy 脚本拉仓工程', 'directory-pool · script+sha256'],
      ]
        .map(
          (p) =>
            `<div style="display:flex;align-items:center;gap:6px;height:28px;padding:0 10px;border-radius:6px;background:var(--bg-3);font-size:11.5px;color:var(--t3)"><span>${W.esc(p[0])}</span><span style="font-weight:600;color:var(--t1)">${W.esc(p[1])}</span></div>`
        )
        .join('')}
      <span style="flex:1"></span>
      <span class="mk-muted" style="font-size:11.5px;align-self:center">原型模拟状态 · 不读写本机真实目录</span>
    </div>`;

    return `
      <div class="mk-window sf-region sf-sans" data-mock-root="pool-dashboard" style="width:1440px;height:auto;min-height:0">
        <div class="mk-pane-head" style="height:42px;padding:0 16px">
          ${W.ico('layers', 'ico sm')}<span class="ttl">目录池与并行互斥控制台</span>
          <span class="mk-badge-soft accent">prototype · 示例数据</span>
          <span class="mk-muted">selector.ownership = ${state.allowBorrowed ? 'any（允许已准入 borrowed）' : 'dedicated（默认专用池）'}</span>
          <span class="sp"></span>
          ${W.badge('LeaseCoordinator 在线', 'success')}
          ${W.btn('重置演示', 'pool-reset', { variant: 'quiet' })}
        </div>
        <div style="padding:12px 16px 14px">
          ${projectStrip}
          ${W.stats([
            { label: '可申领专用槽位', value: String(availDedicated), sub: 'available · enabled · !drain' },
            { label: '互斥占用中（含释放中）', value: String(busyCount), sub: 'active / releasing 均不可领', tone: busyCount ? 'warning' : '' },
            { label: '排队任务 pool_exhausted', value: String(state.queue.length), sub: state.queue.length ? '等待槽位归还唤醒' : '队列为空', tone: state.queue.length ? 'warning' : '' },
            { label: '未准入用户目录', value: String(pendingUser), sub: 'FutuClient1..6 · 分配数恒为 0' },
          ])}
          ${outcomeBox}
          <div class="mk-filter-bar" style="margin-top:2px;margin-bottom:8px">
            ${W.tabs([
              { id: 'all', label: '全部槽位', count: state.slots.length },
              { id: 'dedicated', label: 'AI 专用池', count: state.slots.filter((s) => s.ownership === 'dedicated').length },
              { id: 'borrowed', label: '用户目录', count: state.slots.filter((s) => s.ownership === 'borrowed').length },
              { id: 'quarantined', label: '已隔离', count: state.slots.filter((s) => s.state === 'quarantined').length },
            ], state.tab, 'pool-tab')}
            <span style="flex:1"></span>
            ${W.btn(state.allowBorrowed ? '关闭借用 borrowed' : '允许借用已准入 borrowed', 'pool-toggle-borrowed', { variant: state.allowBorrowed ? 'primary' : 'quiet' })}
          </div>
          <div style="display:grid;grid-template-columns:minmax(0,1fr) 330px;gap:12px;align-items:start">
            <div class="mk-table-wrap" style="min-width:0">
              ${tbl}
              ${state.queue.length ? `<div title="${W.esc(state.queue.map((q) => q.title).join('、'))}" style="margin-top:8px;padding:5px 8px;border-radius:6px;background:var(--bg-3);font-size:11.5px;color:var(--t2);overflow:hidden;white-space:nowrap;text-overflow:ellipsis"><strong>等待队列（FIFO）：</strong>${state.queue.map((q) => W.esc(q.title)).join('、')} —— 只等专用池槽位归还唤醒，绝不插队抢用户目录</div>` : ''}
              <div class="mk-muted" style="font-size:11px;margin-top:8px;line-height:16px">红线：不删 .ftc/locks/*.lock（flock inode）· 禁 reset --hard / git clean（保热缓存）· 未归档 untracked 不删 · 只杀核对 start token 的本租约 PGID · 不自动 ftc push</div>
            </div>
            <div>
              <div style="margin-bottom:10px">${W.card({
                title: selected ? `详情 · ${selected.name}` : '槽位详情',
                icon: 'database',
                body: (selected ? W.kv(detailRows.map((r) => [r[0], typeof r[1] === 'string' && r[1].includes('<span') ? W.html(r[1]) : r[1]]), '86px') : '') + quarantineLine + detailActions,
              })}</div>
              ${W.card({
                title: '互斥租约事件账本',
                meta: '最新 5 条',
                icon: 'activity',
                body: eventList,
              })}
            </div>
          </div>
        </div>
      </div>`;
  }

  root.WORKSTATION_MOCKUPS = root.WORKSTATION_MOCKUPS || [];
  root.WORKSTATION_MOCKUPS.push({
    id: 'pool-dashboard',
    title: '目录池与并行互斥控制台（DirectoryPool Console）',
    shortTitle: '目录池与互斥控制台',
    group: 'mock',
    badge: '目录池新设计稿',
    lead: '针对 /Users/tbd/Git 下 FutuClient1..N 多本地目录并行开发的专属管理台：顶部展示不同 Project 使用不同隔离策略（directory-pool / worktree / multi-worktree / 脚本沙箱池），主表用 Tern 原生单行表格区分 AI 专用 dedicated 槽位与默认未准入受保护的用户 borrowed 目录。所有按钮都可点击：模拟并发申领验证“宁可排队也绝不抢 FutuClient1”、体验 releasing→备份→精准还原→原子归还两阶段释放与排队唤醒、模拟清理失败进 quarantine 及对账恢复、drain 收回目录自用。',
    badges: ['FutuClient1..6 默认准入保护可交互验证', '两阶段释放与 quarantine 状态机可操作', 'Tern 原生 sf-* 组件 · TSX TSP 同构'],
    nativeWidth: 1440,
    nativeHeight: 860,
    widthFitOnly: true,
    notes: [
      ['落地代码与 CLI', 'Broker：packages/workspace/src/pool/{directory-pool-broker,slot-snapshot-backup,slot-restore,pool-workspace-provider}.ts（M1-LPB-01）；互斥：lease-coordinator.ts / host-lock.ts / path-guards.ts（M0-LPB-01）；ftc/脚本：ftc-adapter.ts / script-bootstrap.ts（M1-LPB-02）；CLI/API：ws pool（apps/workstation/src/commands/pool.ts）与 pool.* RPC（apps/workstationd/src/routes/pool.ts）（M3-LPB-01）'],
      ['界面载体', '本面板既可作为 Tern Luau Mission Control 的「池与互斥」视图（views/pool.luau），也可由官方 @stencil-hq/tern TSX TSP SDK 写成原生 TSP 面板（.sf-stats/.sf-tabs/.sf-table/.sf-card 一一对应，无需 Electron）'],
      ['建议实操', '不要直接把你正在用的 FutuClient1..6 全 admit 进池。推荐用专用父目录（如 /Users/tbd/Git/FutuPool）建 A1..A3 专用槽位给 AI 并行；手用目录只在需要时临时 import + admit，想拿回自己写代码点 drain（不打断当前任务，任务结束归还 disabled 给你）'],
      ['数据诚实声明', '本原型所有目录路径、分支名、SHA 与状态均为演示数据（分支命名取自只读观察到的真实命名），点击按钮只修改页面内 JS state，绝不执行任何 shell/git/ftc 命令'],
    ],
    createState(params = {}) {
      return makeInitialState(params || {});
    },
    renderToolbar(state) {
      const W = M();
      return `<span class="lbl">并发与释放推演</span>${W.btn('模拟 3 个并发任务申领', 'pool-sim-concurrent', { variant: 'primary' })}${W.btn('① 开始两阶段释放（转 releasing+备份）', 'pool-begin-release', { variant: 'quiet' })}${W.btn('② 健康门禁并归还（唤醒队列）', 'pool-finish-release', { variant: 'quiet' })}${W.btn('模拟清理失败 → quarantine', 'pool-sim-quarantine', { variant: 'quiet' })}`;
    },
    render(state) {
      return renderBody(state);
    },
    action(state, act, ds) {
      const findSlot = (id) => state.slots.find((s) => s.id === id);
      if (act === 'pool-select') {
        const filtered = filterSlots(state);
        const item = filtered[Number(ds.idx)];
        if (item) state.selectedId = item.id;
        return true;
      }
      if (act === 'pool-tab') {
        state.tab = ds.id || 'all';
        return true;
      }
      if (act === 'pool-reset') {
        const fresh = makeInitialState({ tab: state.tab });
        Object.keys(state).forEach((k) => delete state[k]);
        Object.assign(state, fresh);
        return true;
      }
      if (act === 'pool-toggle-borrowed') {
        state.allowBorrowed = !state.allowBorrowed;
        pushEvent(state, 'info', `PoolSelector.ownership 切换为 ${state.allowBorrowed ? 'any（仅放行已 admit 的 borrowed）' : 'dedicated（默认专用池）'}`);
        if (state.allowBorrowed && state.queue.length) {
          const woke = tryDispatchQueued(state);
          if (woke.length) {
            state.outcome = { tone: 'success', title: `开启借用后，${woke.length} 个排队任务领到已准入的 borrowed 槽位`, detail: '仍未 admit 的用户目录（如 FutuClient1）继续受保护。' };
          }
        }
        return true;
      }
      if (act === 'pool-sim-concurrent') {
        doConcurrentDispatch(state);
        return true;
      }
      if (act === 'pool-begin-release' || act === 'pool-release-one') {
        let target = act === 'pool-release-one' ? findSlot(ds.id) : state.slots.find((s) => s.state === 'active' && s.taskId && s.taskId !== 'task-skel');
        if (!target) target = state.slots.find((s) => s.state === 'active');
        if (!target) {
          state.outcome = { tone: 'info', title: '当前没有处于 active 的槽位可释放', detail: '请先点「模拟 3 个并发任务申领」让任务占用槽位。' };
          return true;
        }
        target.state = 'releasing';
        target.dirtyNote = '两阶段释放中（他人不可领）';
        target.bundleSha = `bndl${target.fencing}c41a9e`;
        target.patchSha = `diff${target.fencing}88e2`;
        state.selectedId = target.id;
        pushEvent(state, 'info', `释放① ${target.name} → releasing（租约 released_at 仍 NULL、宿主锁未放）；bundle verify 已过并存 CAS（含未 push commit 保护）`);
        state.outcome = {
          tone: 'info',
          title: `${target.name} 已进入 releasing（清理中仍互斥）且已备份 CAS，此刻并发申领拿不到它`,
          detail: '可点「模拟 3 个并发任务申领」验证 releasing 不被分配；再点「② 健康门禁并归还」完成还原并唤醒排队任务。',
        };
        return true;
      }
      if (act === 'pool-finish-release') {
        const rel = state.slots.filter((s) => s.state === 'releasing');
        if (!rel.length) {
          state.outcome = { tone: 'info', title: '当前没有 releasing 状态的槽位', detail: '先点「① 开始两阶段释放」把 active 槽位转入 releasing。' };
          return true;
        }
        const toNames = [];
        for (const s of rel) {
          if (!s.bundleSha) {
            s.state = 'quarantined';
            s.enabled = false;
            s.quarantineReason = 'cleanup_health_check_failed: 缺少已验证 bundle 备份';
            pushEvent(state, 'warn', `${s.name} 缺少已验证备份 → 健康门禁失败转 quarantined`);
            continue;
          }
          s.treeHash = s.baseTreeHash;
          s.branch = 'detached @ master-base';
          s.ownerTask = '';
          s.taskId = '';
          s.dirtyNote = '基线干净 · 可立即申领';
          if (s.drainAfterRelease) {
            s.state = 'disabled';
            s.enabled = false;
            s.drainAfterRelease = false;
            pushEvent(state, 'ok', `${s.name} 健康门禁过且 drainAfterRelease=1 → 归 disabled 交还用户（不回池）`);
          } else {
            s.state = 'available';
            s.enabled = true;
            pushEvent(state, 'ok', `${s.name} 单事务归还：state=available 与 lease.released_at 同提交；Pods/build 热缓存保留`);
          }
          toNames.push(s.name);
        }
        const woke = tryDispatchQueued(state);
        const wokeNames = woke.map((w) => `${w.q.title}→${w.target.name}`);
        state.outcome = {
          tone: 'success',
          title: `两阶段释放完成：${toNames.join('、')} 已过健康门禁${woke.length ? `，并安全唤醒排队任务（${wokeNames.join('、')}）` : ''}`,
          detail: '槽位状态与 lease 释放同事务提交，归还槽位带热编译缓存立即可用；drain 收回的槽位归 disabled 不还给池。',
        };
        return true;
      }
      if (act === 'pool-sim-quarantine' || act === 'pool-quarantine-slot') {
        let target = act === 'pool-quarantine-slot' ? findSlot(ds.id) : null;
        if (!target) target = state.slots.find((s) => s.state === 'releasing') || state.slots.find((s) => s.state === 'active' && s.taskId && s.taskId !== 'task-skel') || state.slots.find((s) => s.state === 'active');
        if (!target) {
          state.outcome = { tone: 'warning', title: '没有可注入清理异常的 active / releasing 槽位', detail: '先点「模拟 3 个并发任务申领」占用槽位后再试。' };
          return true;
        }
        if (!target.bundleSha) {
          target.bundleSha = `bndl${target.fencing}c41a9e`;
          target.patchSha = `diff${target.fencing}88e2`;
        }
        target.state = 'quarantined';
        target.enabled = false;
        target.quarantineReason = 'cleanup_health_check_failed: 还原后 treeHash 偏离基线 / 外部进程占用（模拟）';
        state.selectedId = target.id;
        if (state.tab === 'dedicated' || state.tab === 'borrowed') state.tab = 'all';
        pushEvent(state, 'warn', `quarantine：${target.name} 进入 quarantined（enabled=0）永不入池；CAS bundle ${target.bundleSha} 保住现场`);
        state.outcome = {
          tone: 'warning',
          title: `${target.name} 已隔离为 quarantined（enabled=false），后续任务 0 分配`,
          detail: '点右侧「对账恢复」重新走“备份→还原→健康门禁”（模拟通过后可回 available）；或点「留现场」转 disabled 供人工查看。',
        };
        return true;
      }
      if (act === 'pool-reconcile') {
        const s = findSlot(ds.id) || findSlot(state.selectedId);
        if (!s || s.state !== 'quarantined') return true;
        s.state = s.drainAfterRelease ? 'disabled' : 'available';
        s.enabled = !s.drainAfterRelease;
        s.drainAfterRelease = false;
        s.treeHash = s.baseTreeHash;
        s.branch = 'detached @ master-base';
        s.ownerTask = '';
        s.taskId = '';
        s.dirtyNote = '基线干净 · 对账恢复';
        s.quarantineReason = '';
        pushEvent(state, 'ok', `reconcile：${s.name} 重新备份+还原，treeHash=${s.treeHash} 等于基线 → ${s.state}`);
        const woke = tryDispatchQueued(state);
        state.outcome = {
          tone: 'success',
          title: `${s.name} 对账恢复通过（treeHash 等于基线）→ ${s.state}`,
          detail: woke.length ? '同时按 FIFO 唤醒了队列任务，全程未触碰未准入用户目录。' : '只有完整通过健康门禁的槽位才允许从 quarantine 回到 available。',
        };
        return true;
      }
      if (act === 'pool-retain') {
        const s = findSlot(ds.id) || findSlot(state.selectedId);
        if (!s) return true;
        s.state = 'disabled';
        s.enabled = false;
        s.drainAfterRelease = false;
        pushEvent(state, 'info', `${s.name} 保留现场转 disabled（不进池），CAS 备份仍保留`);
        state.outcome = { tone: 'info', title: `${s.name} 已保留现场并转 disabled（不参与分配）`, detail: '可用 pool.inspect 打印的 git fetch <bundle> 指引取回未推送提交；处理完点「准入」回池。' };
        return true;
      }
      if (act === 'pool-drain') {
        const s = findSlot(ds.id);
        if (!s || s.state !== 'active') return true;
        s.drainAfterRelease = true;
        state.selectedId = s.id;
        pushEvent(state, 'info', `drain：${s.name} 标 drain_after_release=1（不打断当前任务；释放后直接归 disabled 交还给你）`);
        state.outcome = {
          tone: 'info',
          title: `已标记收回 ${s.name}：当前任务跑完释放后直接归 disabled 归还给你`,
          detail: '它现在既不会被新任务申领，也不会打断正在执行的 Agent。点「① 开始两阶段释放」再「② 归还」可看完归还过程。',
        };
        return true;
      }
      if (act === 'pool-admit') {
        const s = findSlot(ds.id);
        if (!s || (s.state !== 'admission_pending' && s.state !== 'disabled')) return true;
        s.state = 'available';
        s.enabled = true;
        s.drainAfterRelease = false;
        s.baseTreeHash = s.treeHash;
        s.dirtyNote = '已人工准入';
        state.selectedId = s.id;
        pushEvent(state, 'ok', `admit：${s.name} 人工准入通过（记录基线 treeHash → available；${s.ownership === 'borrowed' ? '仍属 borrowed，默认 dedicated 策略不选它' : '加入专用池'}）`);
        state.outcome = s.ownership === 'borrowed'
          ? { tone: 'success', title: `${s.name} 已准入为 available，但归属仍是 borrowed`, detail: '可验证：顶部「允许借用已准入 borrowed」未打开时，默认并发申领依然不会碰它！' }
          : { tone: 'success', title: `${s.name} 已准入加入可用专用池`, detail: '现在空闲专用槽位变多，可再次点击「模拟 3 个并发任务申领」。' };
        return true;
      }
      return false;
    },
  });
})(globalThis);
