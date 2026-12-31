// Interactive SVG flowchart renderer: pan/zoom, upstream/downstream highlight,
// step-by-step scenario playback, standalone SVG export. Classic script for file://.
(function (root) {
  const G = () => root.WORKSTATION_FLOW_GEOM;
  const ICONS = () => root.WORKSTATION_ICONS;

  function esc(s) {
    return String(s ?? '')
      .replaceAll('&', '&amp;')
      .replaceAll('<', '&lt;')
      .replaceAll('>', '&gt;')
      .replaceAll('"', '&quot;');
  }

  function fitText(str, maxW, px) {
    const s = String(str || '');
    const Gref = G();
    if (Gref.textDisplayWidth(s, px) <= maxW) return { text: s, truncated: false };
    let out = '';
    for (const ch of s) {
      if (Gref.textDisplayWidth(out + ch + '…', px) > maxW) break;
      out += ch;
    }
    return { text: out + '…', truncated: true };
  }

  function edgeColorClass(kind) {
    switch (kind) {
      case 'accent':
        return 'k-accent';
      case 'ok':
        return 'k-ok';
      case 'warn':
        return 'k-warn';
      case 'bad':
        return 'k-bad';
      default:
        return '';
    }
  }

  function markerIdFor(edge, highlighted) {
    if (highlighted) return 'fl-arr-accent';
    switch (edge.kind) {
      case 'accent':
        return 'fl-arr-accent';
      case 'ok':
        return 'fl-arr-ok';
      case 'warn':
        return 'fl-arr-warn';
      case 'bad':
        return 'fl-arr-bad';
      default:
        return 'fl-arr-default';
    }
  }

  class FlowViewer {
    constructor(opts) {
      this.viewport = opts.viewport;
      this.onSelect = opts.onSelect || (() => {});
      this.flow = null;
      this.byId = {};
      this.view = { x: 0, y: 0, k: 1 };
      this.selectedNodeId = null;
      this.play = { timer: null, scenario: null, stepIdx: -1, playing: false };
      this.zoomLabel = opts.zoomLabel || null;
      this.playBar = null;
      this._bindEvents();
    }

    _bindEvents() {
      const svg = this._ensureSvg();
      svg.addEventListener('pointerdown', (e) => {
        if (e.button !== 0) return;
        this._drag = {
          startX: e.clientX,
          startY: e.clientY,
          origX: this.view.x,
          origY: this.view.y,
          moved: false,
          targetNode: e.target.closest('.fl-node')?.getAttribute('data-node-id') || null,
        };
        try {
          svg.setPointerCapture(e.pointerId);
        } catch {}
      });
      svg.addEventListener('pointermove', (e) => {
        if (!this._drag) return;
        const dx = e.clientX - this._drag.startX;
        const dy = e.clientY - this._drag.startY;
        if (Math.hypot(dx, dy) > 4) this._drag.moved = true;
        if (this._drag.moved) {
          this.view.x = this._drag.origX + dx;
          this.view.y = this._drag.origY + dy;
          this._applyTransform();
        }
      });
      const endDrag = (e) => {
        if (!this._drag) return;
        const d = this._drag;
        this._drag = null;
        if (!d.moved) {
          if (d.targetNode) this.selectNode(d.targetNode);
          else this.selectNode(null);
        }
      };
      svg.addEventListener('pointerup', endDrag);
      svg.addEventListener('pointercancel', () => {
        this._drag = null;
      });
      svg.addEventListener(
        'wheel',
        (e) => {
          e.preventDefault();
          const rect = svg.getBoundingClientRect();
          const cx = e.clientX - rect.left;
          const cy = e.clientY - rect.top;
          const factor = Math.exp(-e.deltaY * 0.0014);
          this.zoomAt(cx, cy, factor);
        },
        { passive: false }
      );
      if (typeof ResizeObserver !== 'undefined') {
        let first = true;
        this._ro = new ResizeObserver(() => {
          if (first) {
            first = false;
            return;
          }
          if (!this._userZoomed) this.fit();
        });
        this._ro.observe(this.viewport);
      }
    }

    _ensureSvg() {
      if (!this.svg) {
        this.viewport.innerHTML = '<svg class="fl-svg" xmlns="http://www.w3.org/2000/svg"></svg>';
        this.svg = this.viewport.querySelector('svg');
      }
      return this.svg;
    }

    _applyTransform() {
      if (!this.svg) return;
      const g = this.svg.querySelector('.fl-world');
      if (g) g.setAttribute('transform', `translate(${this.view.x.toFixed(2)},${this.view.y.toFixed(2)}) scale(${this.view.k.toFixed(4)})`);
      if (this.zoomLabel) this.zoomLabel.textContent = `${Math.round(this.view.k * 100)}%`;
    }

    zoomAt(cx, cy, factor) {
      const k2 = Math.min(3, Math.max(0.12, this.view.k * factor));
      const real = k2 / this.view.k;
      this.view.x = cx - (cx - this.view.x) * real;
      this.view.y = cy - (cy - this.view.y) * real;
      this.view.k = k2;
      this._userZoomed = true;
      this._applyTransform();
    }

    zoomBy(factor) {
      const rect = this.svg.getBoundingClientRect();
      this.zoomAt(rect.width / 2, rect.height / 2, factor);
    }

    fit() {
      if (!this.flow) return;
      const w = this.viewport.clientWidth || 1200;
      const h = this.viewport.clientHeight || 700;
      const pad = 28;
      const k = Math.min((w - pad * 2) / this.flow.width, (h - pad * 2) / this.flow.height, 1.25);
      this.view.k = k;
      this.view.x = (w - this.flow.width * k) / 2;
      this.view.y = (h - this.flow.height * k) / 2;
      this._userZoomed = false;
      this._applyTransform();
    }

    fitReadable(nodeId) {
      if (!this.flow) return;
      const firstNode =
        (nodeId && this.byId[nodeId]) ||
        (this.flow.scenarios?.[0]?.steps?.[0] && this.byId[this.flow.scenarios[0].steps[0].node]) ||
        this.flow.nodes[0];
      const rect = this.svg.getBoundingClientRect();
      const k = Math.min(1.05, Math.max(0.75, rect.width / 1150));
      this.view.k = k;
      this.view.x = rect.width * 0.36 - (firstNode.x + firstNode.w / 2) * k;
      this.view.y = rect.height * 0.5 - (firstNode.y + firstNode.h / 2) * k;
      this._userZoomed = true;
      this._applyTransform();
    }

    centerOnNode(nodeId, opts = {}) {
      const n = this.byId[nodeId];
      if (!n || !this.svg) return;
      const rect = this.svg.getBoundingClientRect();
      const nx = n.x + n.w / 2;
      const ny = n.y + n.h / 2;
      const targetK = Math.max(this.view.k, opts.minK ?? 0);
      if (targetK !== this.view.k) this.view.k = targetK;
      const targetX = rect.width / 2 - nx * this.view.k;
      const targetY = rect.height / 2 - ny * this.view.k;
      const reduceMotion = window.matchMedia && window.matchMedia('(prefers-reduced-motion: reduce)').matches;
      if (reduceMotion) {
        this.view.x = targetX;
        this.view.y = targetY;
        this._applyTransform();
        return;
      }
      const startX = this.view.x;
      const startY = this.view.y;
      const t0 = performance.now();
      const dur = 280;
      const tick = (now) => {
        const p = Math.min(1, (now - t0) / dur);
        const ease = 1 - Math.pow(1 - p, 3);
        this.view.x = startX + (targetX - startX) * ease;
        this.view.y = startY + (targetY - startY) * ease;
        this._applyTransform();
        if (p < 1 && this.play.playing !== false) requestAnimationFrame(tick);
      };
      requestAnimationFrame(tick);
    }

    loadFlow(flow) {
      this.stopPlayback();
      this.flow = flow;
      this.byId = {};
      for (const n of flow.nodes) this.byId[n.id] = n;
      this.selectedNodeId = null;
      this._renderSvg();
      this.fit();
      this.onSelect(null);
    }

    _renderSvg() {
      const f = this.flow;
      const g = G();
      const icons = ICONS();
      const groupBoxes = f.groups || [];
      const isInGroup = (x, y) => groupBoxes.some((b) => x >= b.x && x <= b.x + b.w && y >= b.y && y <= b.y + b.h);
      const labelObstacles = [
        ...f.nodes,
        ...groupBoxes.map((b) => ({
          x: b.x + 10,
          y: b.y + 4,
          w: Math.max(g.textDisplayWidth(b.title || '', 12) + 16, b.sub ? g.textDisplayWidth(b.sub, 11.5) + 16 : 0),
          h: b.sub ? 44 : 28,
        })),
      ];

      const parts = [];
      parts.push(`<defs>
        <marker id="fl-arr-default" viewBox="0 0 10 10" refX="8.5" refY="5" markerWidth="10" markerHeight="10" markerUnits="userSpaceOnUse" orient="auto-start-reverse"><path d="M1 1.5 L8.5 5 L1 8.5 z" fill="var(--l4)"/></marker>
        <marker id="fl-arr-accent" viewBox="0 0 10 10" refX="8.5" refY="5" markerWidth="10" markerHeight="10" markerUnits="userSpaceOnUse" orient="auto-start-reverse"><path d="M1 1.5 L8.5 5 L1 8.5 z" fill="var(--accent)"/></marker>
        <marker id="fl-arr-ok" viewBox="0 0 10 10" refX="8.5" refY="5" markerWidth="10" markerHeight="10" markerUnits="userSpaceOnUse" orient="auto-start-reverse"><path d="M1 1.5 L8.5 5 L1 8.5 z" fill="var(--ok)"/></marker>
        <marker id="fl-arr-warn" viewBox="0 0 10 10" refX="8.5" refY="5" markerWidth="10" markerHeight="10" markerUnits="userSpaceOnUse" orient="auto-start-reverse"><path d="M1 1.5 L8.5 5 L1 8.5 z" fill="var(--warn)"/></marker>
        <marker id="fl-arr-bad" viewBox="0 0 10 10" refX="8.5" refY="5" markerWidth="10" markerHeight="10" markerUnits="userSpaceOnUse" orient="auto-start-reverse"><path d="M1 1.5 L8.5 5 L1 8.5 z" fill="var(--bad)"/></marker>
      </defs>`);

      parts.push('<g class="fl-world">');

      // Groups
      for (const b of groupBoxes) {
        const cls = b.tone === 'accent' ? 'fl-group-box tone-accent' : b.tone === 'warn' ? 'fl-group-box tone-warn' : 'fl-group-box';
        parts.push(`<rect class="${cls}" x="${b.x}" y="${b.y}" width="${b.w}" height="${b.h}" rx="12"/>`);
        if (b.title) {
          parts.push(`<text class="fl-group-title" x="${b.x + 14}" y="${b.y + 24}">${esc(b.title)}</text>`);
          if (b.sub) {
            parts.push(`<text class="fl-group-sub" x="${b.x + 14}" y="${b.y + 41}">${esc(b.sub)}</text>`);
          }
        }
      }

      // Lifelines
      for (const l of f.lifelines || []) {
        parts.push(`<line x1="${l.x}" y1="${l.from}" x2="${l.x}" y2="${l.to}" stroke="${l.color || 'var(--t4)'}" stroke-opacity="0.35" stroke-dasharray="4 5" stroke-width="1"/>`);
      }

      // Edges (under nodes)
      this.edgeMeta = [];
      for (let i = 0; i < (f.edges || []).length; i++) {
        const e = f.edges[i];
        const pts = g.computePoints(e, this.byId);
        // Trim last 2px so arrowhead tip touches border cleanly
        const d = g.toRoundedSvgPath(pts, 9);
        const mid = markerIdFor(e, false);
        const cls = `fl-edge-path ${edgeColorClass(e.kind)}${e.kind === 'dash' || e.dash ? ' k-dash' : ''}`;
        parts.push(`<g class="fl-edge" data-edge-i="${i}" data-from="${esc(e.from)}" data-to="${esc(e.to)}">`);
        parts.push(`<path class="${cls}" d="${d}" marker-end="url(#${mid})"/>`);
        const lb = g.computeLabelBox(e, pts, labelObstacles, f.width, f.height);
        if (lb && e.label) {
          const bgFill = isInGroup(lb.cx, lb.cy) ? 'var(--bg-3)' : 'var(--bg-1)';
          parts.push(
            `<g class="fl-edge-lb"><rect x="${lb.x.toFixed(1)}" y="${lb.y.toFixed(1)}" width="${lb.w.toFixed(1)}" height="${lb.h}" rx="5" fill="${bgFill}" fill-opacity="0.96"/><text class="fl-edge-label" text-anchor="middle" dominant-baseline="central" x="${lb.cx.toFixed(1)}" y="${lb.cy.toFixed(1)}">${esc(e.label)}</text></g>`
          );
        }
        parts.push('</g>');
        this.edgeMeta.push({ e, from: e.from, to: e.to });
      }

      // Nodes
      for (const n of f.nodes) {
        const toneAttr = n.tone ? ` data-tone="${esc(n.tone)}"` : '';
        parts.push(`<g class="fl-node" data-node-id="${esc(n.id)}"${toneAttr} role="button" tabindex="0">`);
        if (n.kind === 'decision') {
          const c = 11;
          const x = n.x;
          const y = n.y;
          const w = n.w;
          const h = n.h;
          const poly = `M ${x + c} ${y} L ${x + w - c} ${y} L ${x + w} ${y + c} L ${x + w} ${y + h - c} L ${x + w - c} ${y + h} L ${x + c} ${y + h} L ${x} ${y + h - c} L ${x} ${y + c} Z`;
          parts.push(`<path class="fl-node-box" d="${poly}" style="fill: var(--warn-tint); stroke: var(--warn);"/>`);
        } else {
          const rx = n.kind === 'terminal' ? 14 : 10;
          parts.push(`<rect class="fl-node-box" x="${n.x}" y="${n.y}" width="${n.w}" height="${n.h}" rx="${rx}"/>`);
        }

        const iconName = n.icon || (n.kind === 'decision' ? 'git-fork' : n.kind === 'store' ? 'database' : n.kind === 'terminal' ? 'check-circle' : '');
        if (iconName) {
          const inner = icons.get(iconName);
          const color = n.tone === 'ok' ? 'var(--ok-ink)' : n.tone === 'warn' || n.kind === 'decision' ? 'var(--warn-ink)' : n.tone === 'bad' ? 'var(--bad-ink)' : n.tone === 'accent' ? 'var(--accent-ink)' : 'var(--t2)';
          const iy = n.y + n.h / 2 - 8;
          parts.push(
            `<svg x="${(n.x + 13).toFixed(1)}" y="${iy.toFixed(1)}" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="${color}" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" style="color:${color}" aria-hidden="true">${inner}</svg>`
          );
        }

        const textX = iconName ? n.x + 37 : n.x + 12;
        const maxW = n.w - (iconName ? 47 : 24);
        if (n.sub) {
          const tFit = fitText(n.title, maxW, 13);
          const sFit = fitText(n.sub, maxW, 11.5);
          const ty = n.y + n.h / 2 - 2;
          parts.push(`<text class="fl-node-title" x="${textX}" y="${ty.toFixed(1)}">${esc(tFit.text)}</text>`);
          parts.push(`<text class="fl-node-sub" x="${textX}" y="${(ty + 18).toFixed(1)}">${esc(sFit.text)}</text>`);
        } else {
          const tFit = fitText(n.title, maxW, 13);
          const ty = n.y + n.h / 2 + 4.5;
          parts.push(`<text class="fl-node-title" x="${textX}" y="${ty.toFixed(1)}">${esc(tFit.text)}</text>`);
        }
        parts.push('</g>');
      }

      parts.push('</g>');
      const svg = this._ensureSvg();
      svg.setAttribute('viewBox', `0 0 ${this.viewport.clientWidth || 1200} ${this.viewport.clientHeight || 700}`);
      svg.innerHTML = parts.join('');

      // Re-center title text vertically when icon present (title baseline computed above aligns with icon center)
      svg.addEventListener('keydown', (e) => {
        if ((e.key === 'Enter' || e.key === ' ') && e.target.classList.contains('fl-node')) {
          e.preventDefault();
          this.selectNode(e.target.getAttribute('data-node-id'));
        }
      });
    }

    selectNode(id, opts = {}) {
      this.selectedNodeId = id && this.byId[id] ? id : null;
      const svg = this.svg;
      if (!svg) return;
      const relatedNodes = new Set();
      const relatedEdges = new Set();
      if (this.selectedNodeId) {
        relatedNodes.add(this.selectedNodeId);
        const edges = this.flow.edges || [];
        let frontier = [this.selectedNodeId];
        const upSeen = new Set(frontier);
        while (frontier.length) {
          const next = [];
          for (const cur of frontier) {
            edges.forEach((e, i) => {
              if (e.to === cur) {
                relatedEdges.add(i);
                relatedNodes.add(e.from);
                if (!upSeen.has(e.from)) {
                  upSeen.add(e.from);
                  next.push(e.from);
                }
              }
            });
          }
          frontier = next;
        }
        frontier = [this.selectedNodeId];
        const downSeen = new Set(frontier);
        while (frontier.length) {
          const next = [];
          for (const cur of frontier) {
            edges.forEach((e, i) => {
              if (e.from === cur) {
                relatedEdges.add(i);
                relatedNodes.add(e.to);
                if (!downSeen.has(e.to)) {
                  downSeen.add(e.to);
                  next.push(e.to);
                }
              }
            });
          }
          frontier = next;
        }
      }

      svg.querySelectorAll('.fl-node').forEach((el) => {
        const nid = el.getAttribute('data-node-id');
        el.classList.toggle('selected', nid === this.selectedNodeId);
        el.classList.toggle('fl-dimmed', !!this.selectedNodeId && !relatedNodes.has(nid));
      });
      svg.querySelectorAll('.fl-edge').forEach((el) => {
        const idx = Number(el.getAttribute('data-edge-i'));
        const e = this.flow.edges[idx];
        el.classList.toggle('fl-dimmed', !!this.selectedNodeId && !relatedEdges.has(idx));
        el.classList.toggle('crit-hl', !!this.selectedNodeId && relatedEdges.has(idx));
        const p = el.querySelector('path');
        if (p) p.setAttribute('marker-end', `url(#${markerIdFor(e, !!this.selectedNodeId && relatedEdges.has(idx))})`);
      });

      if (!opts.skipCallback) this.onSelect(this.selectedNodeId ? this.byId[this.selectedNodeId] : null);
    }

    // ---------------- Playback ----------------
    startScenario(scenarioId, opts = {}) {
      const list = this.flow.scenarios || [];
      const sc = list.find((s) => s.id === scenarioId) || list[0];
      if (!sc) return;
      this.stopPlayback();
      this.play.scenario = sc;
      this.play.stepIdx = -1;
      this._ensurePlayBar();
      this._renderPlayStep();
      this.stepNext();
      if (opts.autoStart !== false) this._resumeTimer();
    }

    _ensurePlayBar() {
      if (this.playBar) return;
      const bar = document.createElement('div');
      bar.className = 'dl-play-bar';
      bar.innerHTML = `
        <span class="dl-play-step-num" data-p="num">1/1</span>
        <span class="dl-play-text" data-p="text"></span>
        <button class="sf-button" data-size="sm" type="button" data-act="prev">上一步</button>
        <button class="sf-button" data-size="sm" type="button" data-act="toggle">暂停</button>
        <button class="sf-button" data-size="sm" type="button" data-act="next">下一步</button>
        <button class="dl-icon-btn" type="button" title="关闭演示" aria-label="关闭演示" data-act="close">${ICONS().svg('x', 'ico sm')}</button>
      `;
      bar.addEventListener('click', (e) => {
        const btn = e.target.closest('[data-act]');
        if (!btn) return;
        const act = btn.getAttribute('data-act');
        if (act === 'prev') {
          this._pauseTimer();
          this.stepPrev();
        } else if (act === 'next') {
          this._pauseTimer();
          this.stepNext();
        } else if (act === 'toggle') {
          if (this.play.playing) this._pauseTimer();
          else this._resumeTimer();
        } else if (act === 'close') {
          this.stopPlayback();
        }
      });
      this.viewport.appendChild(bar);
      this.playBar = bar;
    }

    _resumeTimer() {
      this._clearTimer();
      this.play.playing = true;
      const btn = this.playBar?.querySelector('[data-act="toggle"]');
      if (btn) btn.textContent = '暂停';
      this.play.timer = setInterval(() => {
        if (this.play.stepIdx >= this.play.scenario.steps.length - 1) {
          this._pauseTimer();
          return;
        }
        this.stepNext();
      }, 2600);
    }

    _pauseTimer() {
      this.play.playing = false;
      this._clearTimer();
      const btn = this.playBar?.querySelector('[data-act="toggle"]');
      if (btn) btn.textContent = '继续';
    }

    _clearTimer() {
      if (this.play.timer) clearInterval(this.play.timer);
      this.play.timer = null;
    }

    stopPlayback() {
      this._clearTimer();
      this.play.playing = false;
      this.play.scenario = null;
      this.play.stepIdx = -1;
      if (this.playBar) {
        this.playBar.remove();
        this.playBar = null;
      }
      if (this.svg) {
        this.svg.querySelectorAll('.fl-node.active-step, .fl-node.visited').forEach((el) => {
          el.classList.remove('active-step', 'visited');
        });
      }
    }

    stepNext() {
      if (!this.play.scenario) return;
      if (this.play.stepIdx < this.play.scenario.steps.length - 1) {
        this.play.stepIdx++;
        this._renderPlayStep();
      } else {
        this._pauseTimer();
      }
    }

    stepPrev() {
      if (!this.play.scenario) return;
      this.play.stepIdx = Math.max(0, this.play.stepIdx - 1);
      this._renderPlayStep();
    }

    _renderPlayStep() {
      const sc = this.play.scenario;
      if (!sc || !this.svg) return;
      const step = sc.steps[this.play.stepIdx];
      if (!step) return;
      this.selectNode(null, { skipCallback: true });
      const activeId = step.node;
      const doneIds = new Set(sc.steps.slice(0, this.play.stepIdx).map((s) => s.node));
      this.svg.querySelectorAll('.fl-node').forEach((el) => {
        const id = el.getAttribute('data-node-id');
        el.classList.toggle('active-step', id === activeId);
        el.classList.toggle('visited', doneIds.has(id));
        el.classList.remove('fl-dimmed');
      });
      this.svg.querySelectorAll('.fl-edge').forEach((el) => el.classList.remove('fl-dimmed'));

      if (this.playBar) {
        this.playBar.querySelector('[data-p="num"]').textContent = `${this.play.stepIdx + 1} / ${sc.steps.length}`;
        this.playBar.querySelector('[data-p="text"]').textContent = step.text;
      }
      if (this.onSelect) {
        const node = this.byId[activeId];
        this.onSelect(node || null, { stepText: step.text, stepNum: this.play.stepIdx + 1, stepTotal: sc.steps.length });
      }
      this.centerOnNode(activeId, { minK: 0.82 });
    }

    // ---------------- Export standalone SVG ----------------
    exportSvg() {
      if (!this.svg || !this.flow) return;
      const rootStyles = getComputedStyle(document.documentElement);
      const tokenNames = [
        '--bg-1', '--bg-2', '--bg-3', '--bg-4', '--bg-5', '--bg-6',
        '--fill-1', '--fill-2', '--fill-3', '--fill-4',
        '--l1', '--l2', '--l3', '--l4',
        '--t1', '--t2', '--t3', '--t4',
        '--accent', '--accent-ink', '--accent-tint', '--accent-border', '--accent-fill',
        '--ok', '--ok-ink', '--ok-tint', '--warn', '--warn-ink', '--warn-tint', '--warn-border',
        '--bad', '--bad-ink', '--bad-tint', '--live', '--live-ink', '--live-tint',
      ];
      const vars = tokenNames.map((n) => `${n}:${rootStyles.getPropertyValue(n).trim()};`).join('');
      const css = `:root{${vars}}text{font-family:'Geist',-apple-system,sans-serif}.fl-group-box{fill:${rootStyles.getPropertyValue('--bg-3')};stroke:${rootStyles.getPropertyValue('--l2')}}.fl-group-box.tone-accent{stroke:var(--accent-border)}.fl-group-box.tone-warn{stroke:var(--warn-border)}.fl-group-title{font:600 12px sans-serif;fill:var(--t2)}.fl-group-sub{font:400 11.5px sans-serif;fill:var(--t3)}.fl-edge-path{fill:none;stroke:var(--l4);stroke-width:1.6}.fl-edge-path.k-accent{stroke:var(--accent)}.fl-edge-path.k-ok{stroke:var(--ok)}.fl-edge-path.k-warn{stroke:var(--warn)}.fl-edge-path.k-bad{stroke:var(--bad)}.fl-edge-path.k-dash{stroke-dasharray:5 4}.fl-edge-label{font:500 11.5px sans-serif;fill:var(--t2)}.fl-node-box{fill:var(--bg-3);stroke:var(--l3);stroke-width:1.2}.fl-node[data-tone="accent"] .fl-node-box{stroke:var(--accent);fill:var(--accent-tint)}.fl-node[data-tone="ok"] .fl-node-box{stroke:var(--ok);fill:var(--ok-tint)}.fl-node[data-tone="warn"] .fl-node-box{stroke:var(--warn);fill:var(--warn-tint)}.fl-node[data-tone="bad"] .fl-node-box{stroke:var(--bad);fill:var(--bad-tint)}.fl-node[data-tone="live"] .fl-node-box{stroke:var(--live);fill:var(--live-tint)}.fl-node-title{font:550 13px sans-serif;fill:var(--t1)}.fl-node-sub{font:400 11.5px sans-serif;fill:var(--t2)}`;
      const clone = this.svg.cloneNode(true);
      clone.setAttribute('width', String(this.flow.width));
      clone.setAttribute('height', String(this.flow.height));
      clone.setAttribute('viewBox', `0 0 ${this.flow.width} ${this.flow.height}`);
      const world = clone.querySelector('.fl-world');
      if (world) world.setAttribute('transform', 'translate(0,0) scale(1)');
      const styleEl = document.createElementNS('http://www.w3.org/2000/svg', 'style');
      styleEl.textContent = css;
      clone.insertBefore(styleEl, clone.firstChild);
      const bgRect = document.createElementNS('http://www.w3.org/2000/svg', 'rect');
      bgRect.setAttribute('width', String(this.flow.width));
      bgRect.setAttribute('height', String(this.flow.height));
      bgRect.setAttribute('fill', rootStyles.getPropertyValue('--bg-1').trim());
      clone.insertBefore(bgRect, styleEl.nextSibling);

      const blob = new Blob([new XMLSerializer().serializeToString(clone)], { type: 'image/svg+xml;charset=utf-8' });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = `workstation-flow-${this.flow.id}.svg`;
      document.body.appendChild(a);
      a.click();
      a.remove();
      setTimeout(() => URL.revokeObjectURL(url), 2000);
    }
  }

  root.WORKSTATION_FlowViewer = FlowViewer;
})(typeof window !== 'undefined' ? window : globalThis);
