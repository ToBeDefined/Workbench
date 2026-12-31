// Real-data roadmap view driven by window.WORKSTATION_PLAN_DATA (generated from plan/tasks/*.json).
(function (root) {
  const esc = (s) =>
    String(s ?? '')
      .replaceAll('&', '&amp;')
      .replaceAll('<', '&lt;')
      .replaceAll('>', '&gt;')
      .replaceAll('"', '&quot;');

  const MS_SHORT = {
    M0: '工程地基',
    M1: 'ACP 与上下文',
    M2: 'Tern 原生体验',
    M3: '移动验证工作流',
    M4: 'GitLab 交付',
    M5: '远程 Runner',
  };

  class RoadmapView {
    constructor(opts) {
      this.scrollEl = opts.scrollEl;
      this.inspectorEl = opts.inspectorEl || null;
      this.state = { milestone: 'all', query: '', gateKind: 'all', onlyCritical: false, selectedId: null };
      this.data = root.WORKSTATION_PLAN_DATA;
      this.byId = {};
      for (const t of this.data.tasks) this.byId[t.id] = t;
      this._bind();
    }

    _bind() {
      this.scrollEl.addEventListener('click', (e) => {
        const el = e.target.closest('[data-rm-act]');
        if (!el) return;
        const act = el.getAttribute('data-rm-act');
        if (act === 'select-task') {
          this.selectTask(el.getAttribute('data-id'));
        } else if (act === 'filter-ms') {
          this.state.milestone = el.getAttribute('data-ms');
          this.render();
        } else if (act === 'toggle-crit') {
          this.state.onlyCritical = !this.state.onlyCritical;
          this.render();
        } else if (act === 'select-dep') {
          this.selectTask(el.getAttribute('data-id'), true);
        }
      });
      this.scrollEl.addEventListener('input', (e) => {
        if (e.target.matches('[data-rm-query]')) {
          this.state.query = e.target.value;
          this.renderMatrixOnly();
        }
      });
      this.scrollEl.addEventListener('change', (e) => {
        if (e.target.matches('[data-rm-gate]')) {
          this.state.gateKind = e.target.value;
          this.renderMatrixOnly();
        }
      });
    }

    mount(params = {}) {
      this.render();
      if (params.task && this.byId[params.task]) this.selectTask(params.task);
      else this.selectTask(this.data.globalCriticalChain[0], false);
    }

    matches(t) {
      const s = this.state;
      if (s.milestone !== 'all' && t.milestone !== s.milestone) return false;
      if (s.onlyCritical && !t.onCriticalPath) return false;
      if (s.gateKind !== 'all' && t.gateKind !== s.gateKind) return false;
      if (s.query) {
        const q = s.query.toLowerCase();
        if (!(t.id.toLowerCase().includes(q) || t.title.toLowerCase().includes(q))) return false;
      }
      return true;
    }

    render() {
      const d = this.data;
      const S = d.totals.sizes;
      const filterBtns = [
        `<button type="button" class="sf-button" data-size="sm" data-variant="${this.state.milestone === 'all' ? 'primary' : ''}" data-rm-act="filter-ms" data-ms="all"><span class="sf-btn-label">全部里程碑</span></button>`,
        ...d.milestones.map(
          (m) =>
            `<button type="button" class="sf-button" data-size="sm" data-variant="${this.state.milestone === m.id ? 'primary' : ''}" data-rm-act="filter-ms" data-ms="${m.id}"><span class="sf-btn-label">${m.id}</span></button>`
        ),
      ].join('');

      const msCards = d.milestones
        .map((m) => {
          const tot = m.count || 1;
          const sW = (m.sizeCounts.S / tot) * 100;
          const mW = (m.sizeCounts.M / tot) * 100;
          const lW = (m.sizeCounts.L / tot) * 100;
          return `<div class="dl-ms-col">
            <div class="dl-ms-head"><span class="dl-ms-title">${m.id} · ${MS_SHORT[m.id] || esc(m.slug)}</span><span class="mk-badge-soft accent">${m.wu} WU</span></div>
            <div class="mk-muted" style="font-size:11.5px">${m.count} 个任务（S:${m.sizeCounts.S} M:${m.sizeCounts.M} L:${m.sizeCounts.L}）· ${m.waveCount} 本地波次</div>
            <div style="display:flex;height:5px;border-radius:3px;overflow:hidden;margin:7px 0 4px;gap:1px">
              <i style="width:${sW}%;background:var(--ok)"></i><i style="width:${mW}%;background:var(--accent)"></i><i style="width:${lW}%;background:var(--live)"></i>
            </div>
            <div class="dl-ms-goal">${esc(m.goal)}</div>
            <div class="mk-muted" style="font-size:11px;margin-bottom:6px">关键链 ${m.localCriticalWu} WU · 最大内部波宽 ${m.maxWaveWidth}</div>
            <div class="dl-ms-gates"><strong>Dogfooding 爬坡：</strong>${esc(m.dogfoodStage)}</div>
          </div>`;
        })
        .join('');

      const critChain = d.globalCriticalChain
        .map((id, i) => {
          const t = this.byId[id];
          const sel = this.state.selectedId === id;
          return `${i > 0 ? `<span style="color:var(--t4);display:flex;align-items:center">${root.WORKSTATION_ICONS.svg('chevron-right', 'ico sm')}</span>` : ''}<button type="button" data-rm-act="select-task" data-id="${id}" class="mk-node-chip${sel ? ' sel' : ''}" style="min-width:126px;padding:6px 9px"><span class="mk-node-chip-n" style="font-size:12px">${id}</span><span class="mk-node-chip-s">${t.size} · ${t.wu} WU · ${esc(t.milestone)}</span></button>`;
        })
        .join('');

      const gateOptions = ['all', ...Object.keys(d.gateKinds || {})]
        .map((k) => `<option value="${k}"${this.state.gateKind === k ? ' selected' : ''}>${k === 'all' ? '全部测试层 gateKind' : k}</option>`)
        .join('');

      this.scrollEl.innerHTML = `<div class="dl-road-inner">
        <div>
          <div style="display:flex;align-items:baseline;justify-content:space-between;margin-bottom:8px;flex-wrap:wrap;gap:6px">
            <div style="font-size:14px;font-weight:600">M0–M5 里程碑接力与 Dogfooding 爬坡</div>
            <div class="mk-muted" style="font-size:12px">数据实时来自 <code>plan/meta.json</code> + <code>plan/tasks/*.json</code>（共 ${d.totals.tasks} 任务 · ${d.totals.wu} WU · S:${S.S} M:${S.M} L:${S.L}）· 默认里程碑火车推进</div>
          </div>
          <div class="dl-ms-grid">${msCards}</div>
        </div>

        <div>
          <div style="font-size:14px;font-weight:600;margin-bottom:4px">全局关键路径（${d.totals.globalCriticalTaskCount} 个任务 · ${d.totals.globalCriticalWu} WU）</div>
          <div class="mk-muted" style="font-size:12px;margin-bottom:10px">决定最短墙钟时间的瓶颈链；非关键路径任务只有在不抢占关键路径资源槽位时才并行。</div>
          <div style="display:flex;flex-wrap:wrap;gap:5px;align-items:center">${critChain}</div>
        </div>

        <div>
          <div style="display:flex;align-items:center;justify-content:space-between;gap:10px;flex-wrap:wrap;margin-bottom:8px">
            <div style="font-size:14px;font-weight:600">任务 × 里程碑内波次矩阵（每个小格 = 一个真实任务）</div>
            <div style="display:flex;gap:6px;align-items:center;flex-wrap:wrap">
              <input class="mk-touch-input" data-rm-query aria-label="搜索任务 ID 或标题" placeholder="搜索任务 ID 或标题…" value="${esc(this.state.query)}" style="height:28px;min-height:28px;padding:0 10px;font-size:12px;width:210px"/>
              <select class="dl-select" data-rm-gate aria-label="按测试层筛选">${gateOptions}</select>
              <button type="button" class="sf-button" data-size="sm" data-variant="${this.state.onlyCritical ? 'primary' : ''}" data-rm-act="toggle-crit"><span class="sf-btn-label">仅高亮关键路径</span></button>
            </div>
          </div>
          <div style="font-size:11.5px;color:var(--t3);margin-bottom:8px">颜色含义：<span style="color:var(--accent-ink);font-weight:600">蓝框实底</span> = 全局关键路径任务；普通灰底 = 非关键路径任务；过滤不匹配的项降低不透明度（dim 而非重排跳动）。点击任意小格在下方查看任务卡详情。</div>
          <div data-rm-matrix style="overflow-x:auto;padding-bottom:4px">${this.renderMatrixHtml()}</div>
          <div data-rm-task-detail style="margin-top:14px">${this.renderSelectedDetail()}</div>
        </div>
      </div>`;
    }

    renderMatrixOnly() {
      const m = this.scrollEl.querySelector('[data-rm-matrix]');
      if (m) m.innerHTML = this.renderMatrixHtml();
      const d = this.scrollEl.querySelector('[data-rm-task-detail]');
      if (d) d.innerHTML = this.renderSelectedDetail();
    }

    renderMatrixHtml() {
      const d = this.data;
      const maxWave = Math.max(...d.milestones.map((m) => m.waveCount));
      const colTemplate = `grid-template-columns:118px repeat(${maxWave}, minmax(64px, 1fr))`;
      let html = `<div style="min-width:${160 + maxWave * 64}px;display:flex;flex-direction:column;gap:5px">`;
      html += `<div style="display:grid;${colTemplate};gap:5px;font-size:11px;color:var(--t3);font-weight:500"><div></div>${Array.from({ length: maxWave }, (_, w) => `<div style="padding-left:5px">W${w}</div>`).join('')}</div>`;
      for (const ms of d.milestones) {
        const rowTasks = d.tasks.filter((t) => t.milestone === ms.id);
        html += `<div style="display:grid;${colTemplate};gap:5px;align-items:stretch">
          <div style="display:flex;align-items:center;font-size:12px;font-weight:600;color:var(--t1);padding:4px 4px 4px 0">${ms.id}<span class="mk-muted" style="font-weight:400;margin-left:5px;font-size:11px">${ms.count} 项</span></div>`;
        for (let w = 0; w < maxWave; w++) {
          const waveTasks = rowTasks.filter((t) => t.localWave === w).sort((a, b) => a.id.localeCompare(b.id));
          html += `<div style="display:flex;flex-wrap:wrap;gap:3px;align-content:flex-start;padding:5px;border-radius:6px;background:${waveTasks.length ? 'var(--bg-2)' : 'transparent'};min-height:34px;box-shadow:${waveTasks.length ? 'inset 0 0 0 1px var(--l1)' : 'none'}">`;
          for (const t of waveTasks) {
            const hit = this.matches(t);
            const isSel = this.state.selectedId === t.id;
            const bg = t.onCriticalPath ? 'var(--accent-tint)' : 'var(--fill-3)';
            const ring = isSel ? 'box-shadow:0 0 0 2px var(--accent);' : t.onCriticalPath ? 'box-shadow:inset 0 0 0 1px var(--accent);' : '';
            const borderCol = t.onCriticalPath ? 'var(--accent-ink)' : 'var(--t2)';
            html += `<button type="button" title="${esc(t.id)} · ${esc(t.title)}（${t.size} / ${t.gateKind}）" data-rm-act="select-task" data-id="${t.id}" style="width:16px;height:16px;border-radius:4px;border:0;padding:0;cursor:pointer;background:${bg};opacity:${hit ? 1 : 0.2};${ring}" aria-label="${esc(t.id)}"></button>`;
          }
          html += `</div>`;
        }
        html += `</div>`;
      }
      html += `</div>`;
      return html;
    }

    selectTask(id, reveal = true) {
      if (!this.byId[id]) return;
      this.state.selectedId = id;
      if (reveal) {
        this.state.query = '';
        this.state.gateKind = 'all';
        const t = this.byId[id];
        this.state.milestone = 'all';
        this.render();
      } else {
        const d = this.scrollEl.querySelector('[data-rm-task-detail]');
        if (d) d.innerHTML = this.renderSelectedDetail();
        // Update selected rings
        this.scrollEl.querySelectorAll('[data-rm-act="select-task"]').forEach((el) => {
          if (el.classList.contains('mk-node-chip')) {
            el.classList.toggle('sel', el.getAttribute('data-id') === id);
          } else {
            const tid = el.getAttribute('data-id');
            const t = this.byId[tid];
            el.style.boxShadow = tid === id ? '0 0 0 2px var(--accent)' : t && t.onCriticalPath ? 'inset 0 0 0 1px var(--accent)' : '';
          }
        });
      }
    }

    renderSelectedDetail() {
      const t = this.byId[this.state.selectedId];
      if (!t) return '';
      const M = root.WORKSTATION_MK;
      return M.card({
        title: `${t.id} · ${t.title}`,
        meta: `${t.size}（${t.wu} WU）· ${t.priority} · ${t.gateKind} · stream: ${t.stream}`,
        icon: 'check-circle',
        end: `${t.onCriticalPath ? M.badge('全局关键路径', 'accent') : ''} ${M.badge(`里程碑波次 W${t.localWave} / 全局 W${t.globalWave}`, 'neutral')}`,
        body:
          `<div style="display:grid;grid-template-columns:repeat(auto-fit,minmax(240px,1fr));gap:14px">
            <div>
              <div style="font-size:12px;font-weight:600;margin-bottom:5px">直接依赖（${t.dependsOn.length}）· 点击跳转</div>
              <div class="dl-chip-wrap">${t.dependsOn.length ? t.dependsOn.map((d) => `<button type="button" class="dl-task-chip" data-rm-act="select-dep" data-id="${d}">${d}</button>`).join('') : '<span class="mk-muted" style="font-size:12px">无（首批可启动）</span>'}</div>
              <div style="font-size:12px;font-weight:600;margin:10px 0 5px">涉及包与下游剩余关键权重</div>
              <div class="mk-muted" style="font-size:12px">${t.packages.map(esc).join(', ')} · 下游关键链权重 ${t.downstreamWu} WU</div>
            </div>
            <div>
              <div style="font-size:12px;font-weight:600;margin-bottom:5px">声明的文件所有权（${t.filesCount} 项，禁越界）</div>
              <div class="mk-codebox" style="max-height:132px;overflow:auto;font-size:11.5px">${t.files.map(esc).join('\n')}</div>
            </div>
          </div>`,
      });
    }
  }

  root.WORKSTATION_RoadmapView = RoadmapView;
})(globalThis);
