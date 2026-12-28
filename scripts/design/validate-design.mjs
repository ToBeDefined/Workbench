#!/usr/bin/env node
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import fs from 'node:fs';
import { loadBacklog } from '../plan/validate-and-render.mjs';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const JS_DIR = path.join(ROOT, 'docs/design/assets/js');
for (const f of [
  'icons.js',
  'flow-geom.js',
  'flows-core.js',
  'flows-context-ui.js',
  'flows-delivery-remote.js',
  'flows-workspace.js',
  'flows-pool.js',
  'flows-remote-security.js',
  'flows-data.js',
  'plan-data.js',
  'mockups-core.js',
  'mockups-more.js',
  'mockups-pool.js',
]) {
  const p = path.join(JS_DIR, f);
  if (fs.existsSync(p)) await import(pathToFileURL(p).href);
}

const G = globalThis.WB_FLOW_GEOM;
const ICONS = globalThis.WB_ICONS;
const FLOWS = globalThis.WB_FLOWS || [];
const { tasks } = loadBacklog(ROOT);
const knownTaskIds = new Set(tasks.map((t) => t.id));

const errors = [];
const warnings = [];

for (const flow of FLOWS) {
  const where = `[flow:${flow.id}]`;
  const byId = {};
  for (const n of flow.nodes) {
    if (byId[n.id]) errors.push(`${where} duplicate node id ${n.id}`);
    byId[n.id] = n;
    if (n.icon && !ICONS.has(n.icon)) errors.push(`${where} node ${n.id} uses unknown icon '${n.icon}'`);
    for (const tid of n.tasks || []) {
      if (!knownTaskIds.has(tid)) errors.push(`${where} node ${n.id} references unknown task id '${tid}'`);
    }
    if (n.x < 0 || n.y < 0 || n.x + n.w > flow.width || n.y + n.h > flow.height) {
      errors.push(`${where} node ${n.id} extends outside canvas bounds`);
    }
  }

  for (let i = 0; i < flow.nodes.length; i++) {
    for (let j = i + 1; j < flow.nodes.length; j++) {
      if (G.rectsOverlap(flow.nodes[i], flow.nodes[j], -2)) {
        errors.push(`${where} nodes overlap: ${flow.nodes[i].id} and ${flow.nodes[j].id}`);
      }
    }
  }

  const groupTitleBoxes = (flow.groups || [])
    .filter((g) => g.title)
    .map((g) => {
      const w = Math.max(G.textDisplayWidth(g.title, 12) + 16, g.sub ? G.textDisplayWidth(g.sub, 11.5) + 16 : 0);
      return { x: g.x + 10, y: g.y + 4, w, h: g.sub ? 44 : 28 };
    });
  const labelObstacles = [...flow.nodes, ...groupTitleBoxes];
  const placedLabels = [];

  for (const e of flow.edges) {
    if (!byId[e.from] || !byId[e.to]) {
      errors.push(`${where} edge references unknown node ${e.from}->${e.to}`);
      continue;
    }
    const pts = G.computePoints(e, byId);
    for (let s = 0; s < pts.length - 1; s++) {
      const dx = Math.abs(pts[s + 1][0] - pts[s][0]);
      const dy = Math.abs(pts[s + 1][1] - pts[s][1]);
      if (dx > 0.5 && dy > 0.5) {
        errors.push(`${where} edge ${e.from}->${e.to} segment #${s} not orthogonal: ${pts[s]} -> ${pts[s + 1]}`);
      }
      for (const n of flow.nodes) {
        if (n.id === e.from || n.id === e.to) continue;
        if (G.segIntersectsRectStrict(pts[s], pts[s + 1], n, 2)) {
          errors.push(`${where} edge ${e.from}->${e.to} seg#${s} crosses node '${n.id}' (${pts[s]} -> ${pts[s+1]})`);
        }
      }
    }
    const lb = G.computeLabelBox(e, pts, labelObstacles, flow.width, flow.height);
    if (lb) {
      for (const n of labelObstacles) {
        if (G.rectsOverlap(lb, n, 0)) {
          errors.push(`${where} edge label '${e.label}' (${e.from}->${e.to}) overlaps box at [${Math.round(lb.x)},${Math.round(lb.y)}]`);
          break;
        }
      }
      for (const pl of placedLabels) {
        if (G.rectsOverlap(pl, lb, 0)) errors.push(`${where} labels overlap: '${e.label}' overlaps an existing label`);
      }
      placedLabels.push(lb);
      if (lb.w > 460) warnings.push(`${where} wide label (${Math.round(lb.w)}px): '${e.label}'`);
    }
  }

  for (const sc of flow.scenarios || []) {
    for (const st of sc.steps) {
      if (!byId[st.node]) errors.push(`${where} scenario '${sc.id}' references unknown node '${st.node}'`);
    }
  }
}

// Mockup rendered HTML checks: no double-escaped markup, balanced core tags
for (const def of globalThis.WB_MOCKUPS || []) {
  const states = [def.createState({}), def.createState({ scene: 'ready', tab: 'mr' }), def.createState({ scene: 'running', tab: 'evidence' }), def.createState({ layout: 'phone', tab: 'tasks' }), def.createState({ layout: 'desktop', tab: 'gates' }), def.createState({ mode: 'split' })];
  for (const st of states) {
    const html = def.render(st);
    const escMatch = html.match(/&lt;\/?(span|div|button|svg|p)\b/);
    if (escMatch) errors.push(`[mock:${def.id}] contains double-escaped HTML tag text near ${escMatch.index}`);
    for (const [tag, closeTag] of [['div', '</div>'], ['span', '</span>'], ['button', '</button>'], ['section', '</section>']]) {
      const o = (html.match(new RegExp(`<${tag}\\b`, 'g')) || []).length;
      const c = html.split(closeTag).length - 1;
      if (o !== c) errors.push(`[mock:${def.id}] unbalanced <${tag}> tags: ${o} vs ${c}`);
    }
  }
}

console.log(`Flows checked: ${FLOWS.length} (${FLOWS.reduce((a, f) => a + f.nodes.length, 0)} nodes, ${FLOWS.reduce((a, f) => a + f.edges.length, 0)} edges), mockups checked: ${(globalThis.WB_MOCKUPS || []).length}`);
for (const w of warnings) console.log('WARN:', w);
if (errors.length) {
  console.error(`Design validation FAILED (${errors.length} issues):`);
  for (const e of errors) console.error('  - ' + e);
  process.exit(1);
}
console.log('Design validation OK: 0 node overlaps, 0 non-orthogonal segments, 0 edge-through-node crossings, 0 label overlaps, all task IDs valid.');
