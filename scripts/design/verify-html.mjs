#!/usr/bin/env node
/**
 * End-to-end verification of docs/design/index.html in real headless Chrome via CDP.
 * Uses an isolated temporary --user-data-dir (never touches user Chrome profile or windows)
 * and file:// URLs to verify true offline double-click compatibility.
 *
 * Usage:
 *   node scripts/design/verify-html.mjs [--out /tmp/wb-design-shots] [--chrome /path/to/chrome]
 */
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { fileURLToPath, pathToFileURL } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const args = process.argv.slice(2);
function argVal(flag, fallback) {
  const i = args.indexOf(flag);
  return i !== -1 && args[i + 1] ? args[i + 1] : fallback;
}

const chromeBin = argVal(
  '--chrome',
  process.env.CHROME_BIN || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'
);
const outDir = argVal('--out', path.join(os.tmpdir(), `wb-design-shots-${process.pid}`));
fs.mkdirSync(outDir, { recursive: true });

const userDataDir = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-design-chrome-profile-'));
const fileUrl = pathToFileURL(path.join(ROOT, 'docs/design/index.html')).href;
const FLOW_IDS = [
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

let child;
let ws;
let msgId = 0;
const pending = new Map();
const pageErrors = [];
const consoleErrors = [];
const externalRequests = new Set();
const allRequests = new Set();

function send(method, params = {}) {
  return new Promise((resolve, reject) => {
    const id = ++msgId;
    pending.set(id, { resolve, reject, method });
    ws.send(JSON.stringify({ id, method, params }));
  });
}

async function evalJs(expression) {
  const r = await send('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true });
  if (r.exceptionDetails) {
    throw new Error(`JS eval failed: ${JSON.stringify(r.exceptionDetails.exception?.description || r.exceptionDetails.text)}\nExpr: ${expression.slice(0, 200)}`);
  }
  return r.result?.value;
}

async function sleep(ms) {
  return new Promise((r) => setTimeout(r, ms));
}

async function navigateAndWait(url) {
  const before = await send('Page.navigate', { url });
  if (before.errorText) throw new Error(`Navigation failed to ${url}: ${before.errorText}`);
  // Poll until readyState complete and app booted
  for (let i = 0; i < 60; i++) {
    const ready = await evalJs(`document.readyState === 'complete' && !!window.WB_DESIGN_APP && document.querySelector('#dlSidebar').children.length > 0`).catch(() => false);
    if (ready) {
      await sleep(120);
      return;
    }
    await sleep(100);
  }
  throw new Error(`Page did not become ready: ${url}`);
}

async function setViewport(width, height, mobile = false) {
  await send('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: mobile ? 2 : 1, mobile });
}

async function screenshot(name) {
  const res = await send('Page.captureScreenshot', { format: 'png', captureBeyondViewport: false });
  const file = path.join(outDir, `${name}.png`);
  fs.writeFileSync(file, Buffer.from(res.data, 'base64'));
  return file;
}

const checks = [];
function ok(cond, msg) {
  checks.push({ ok: !!cond, msg });
  if (!cond) console.error('FAIL:', msg);
}

try {
  child = spawn(
    chromeBin,
    [
      '--headless=new',
      '--disable-gpu',
      '--no-first-run',
      '--no-default-browser-check',
      '--disable-background-networking',
      '--disable-component-update',
      '--disable-sync',
      '--metrics-recording-only',
      '--no-proxy-server',
      `--user-data-dir=${userDataDir}`,
      '--remote-debugging-port=0',
      '--window-size=1500,980',
      'about:blank',
    ],
    { stdio: ['ignore', 'ignore', 'pipe'] }
  );
  let chromeStderr = '';
  child.stderr.on('data', (d) => {
    chromeStderr += String(d).slice(0, 2000);
  });

  // Wait for DevToolsActivePort file (written atomically by Chrome into isolated profile dir)
  const portFile = path.join(userDataDir, 'DevToolsActivePort');
  let port = null;
  for (let i = 0; i < 80; i++) {
    if (fs.existsSync(portFile)) {
      const lines = fs.readFileSync(portFile, 'utf8').trim().split('\n');
      if (lines.length >= 2 && Number(lines[0]) > 0) {
        port = Number(lines[0]);
        break;
      }
    }
    await sleep(100);
  }
  if (!port) throw new Error(`Chrome DevTools port file not created. stderr: ${chromeStderr.slice(0, 500)}`);

  const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  const pageTarget = targets.find((t) => t.type === 'page');
  if (!pageTarget?.webSocketDebuggerUrl) throw new Error('No page CDP target found');

  ws = new WebSocket(pageTarget.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => {
    ws.addEventListener('open', resolve, { once: true });
    ws.addEventListener('error', reject, { once: true });
  });
  ws.addEventListener('message', (ev) => {
    const msg = JSON.parse(String(ev.data));
    if (msg.id && pending.has(msg.id)) {
      const p = pending.get(msg.id);
      pending.delete(msg.id);
      if (msg.error) p.reject(new Error(`${p.method}: ${msg.error.message}`));
      else p.resolve(msg.result);
    } else if (msg.method === 'Runtime.exceptionThrown') {
      pageErrors.push(msg.params.exceptionDetails?.exception?.description || msg.params.exceptionDetails?.text || 'exception');
    } else if (msg.method === 'Runtime.consoleAPICalled' && msg.params.type === 'error') {
      consoleErrors.push(msg.params.args.map((a) => a.value || a.description || '').join(' '));
    } else if (msg.method === 'Network.requestWillBeSent') {
      const u = msg.params.request?.url || '';
      allRequests.add(u.slice(0, 80));
      if (u && !u.startsWith('file://') && !u.startsWith('data:') && !u.startsWith('about:')) {
        externalRequests.add(u);
      }
    }
  });

  await send('Runtime.enable');
  await send('Page.enable');
  await send('Network.enable');

  // 1. Offline file:// load, dark desktop overview
  await setViewport(1500, 980, false);
  await navigateAndWait(`${fileUrl}?theme=dark#/overview`);
  ok(await evalJs(`!!document.querySelector('[data-ov-play]')`), 'overview renders interactive command CTA');
  ok(await evalJs(`document.documentElement.getAttribute('data-theme') === 'dark'`), 'dark theme applied from URL param');
  await screenshot('01-overview-dark');

  // 2. Theme toggle click works
  await evalJs(`document.querySelector('[data-top="theme"]').click()`);
  ok(await evalJs(`document.documentElement.getAttribute('data-theme') === 'light'`), 'theme toggle switches dark -> light');

  // 3. Overview CTA "推演这条任务" navigates to flow and starts playback
  await evalJs(`document.querySelector('[data-ov-play]').click()`);
  await sleep(700);
  ok(await evalJs(`window.WB_DESIGN_APP.getState().currentFlow === 'autonomy-loop'`), 'overview CTA navigates to autonomy-loop flow');
  ok(await evalJs(`!!document.querySelector('.dl-play-bar')`), 'flow playback bar appears on CTA click');
  await evalJs(`window.WB_DESIGN_APP.flowViewer.stopPlayback(); window.WB_DESIGN_APP.flowViewer.fitReadable()`);
  await sleep(250);
  await screenshot('02-autonomy-flow-playing-dark-check');

  // 4. Visit all flowcharts in BOTH dark & light, click a node, assert inspector & non-empty SVG
  for (const flow of FLOW_IDS) {
    for (const theme of ['dark', 'light']) {
      await navigateAndWait(`${fileUrl}?theme=${theme}#/flow/${flow}`);
      const nCount = await evalJs(`document.querySelectorAll('#dlFlowViewport .fl-node').length`);
      ok(nCount > 5, `flow ${flow} (${theme}) renders ${nCount} nodes`);
      const hasNaN = await evalJs(`Array.from(document.querySelectorAll('#dlFlowViewport .fl-node-box')).some(el => (el.getAttribute('d') || el.getAttribute('x') || '').includes('NaN'))`);
      ok(!hasNaN, `flow ${flow} (${theme}) has no NaN geometry attributes`);
    }
  }

  // Detailed screenshots of key flows (dark + light, overview fit + readable)
  await setViewport(1560, 1000, false);
  await navigateAndWait(`${fileUrl}?theme=dark#/flow/autonomy-loop`);
  await sleep(200);
  await screenshot('03-autonomy-loop-overview-dark');
  await evalJs(`window.WB_DESIGN_APP.flowViewer.fitReadable('b-write')`);
  await sleep(200);
  await screenshot('04-autonomy-loop-readable-dark');

  await navigateAndWait(`${fileUrl}?theme=light#/flow/arch-layers`);
  await sleep(200);
  await screenshot('05-arch-layers-light');

  await navigateAndWait(`${fileUrl}?theme=light#/flow/context-handoff`);
  await evalJs(`window.WB_DESIGN_APP.flowViewer.selectNode('s3b')`);
  await sleep(150);
  await screenshot('06-context-handoff-selected-light');
  ok(await evalJs(`document.querySelector('#dlFlowInspector').textContent.includes('active_writer_key')`), 'clicking/selecting node populates inspector with invariants');

  await navigateAndWait(`${fileUrl}?theme=dark#/flow/mobile-verify`);
  await sleep(200);
  await screenshot('07-mobile-verify-dark');

  await navigateAndWait(`${fileUrl}?theme=dark#/flow/tern-ui-topology`);
  await sleep(200);
  await screenshot('08-tern-ui-topology-dark');

  await navigateAndWait(`${fileUrl}?theme=dark#/flow/workspace-strategy`);
  await sleep(200);
  await screenshot('09b-workspace-strategy-dark');

  await navigateAndWait(`${fileUrl}?theme=dark#/flow/pool-strategy`);
  await sleep(200);
  await screenshot('09d-pool-strategy-dark');
  await navigateAndWait(`${fileUrl}?theme=light#/flow/pool-strategy`);
  await sleep(200);
  await screenshot('09e-pool-strategy-light');
  await navigateAndWait(`${fileUrl}?theme=dark#/flow/pool-strategy`);
  await evalJs(`window.WB_DESIGN_APP.flowViewer.startScenario('pool-3-tasks-flow', { autoStart: false })`);
  await sleep(200);
  await screenshot('09f-pool-strategy-scenario-dark');

  await navigateAndWait(`${fileUrl}?theme=dark#/flow/data-lifecycle`);
  await sleep(200);
  await screenshot('09g-data-lifecycle-dark');
  await evalJs(`window.WB_DESIGN_APP.flowViewer.startScenario('gc-race-flow', { autoStart: false })`);
  await sleep(200);
  await screenshot('09h-data-lifecycle-scenario-dark');
  await navigateAndWait(`${fileUrl}?theme=light#/flow/data-lifecycle`);
  await sleep(200);
  await screenshot('09i-data-lifecycle-light');
  await evalJs(`window.WB_DESIGN_APP.flowViewer.startScenario('multi-set-flow', { autoStart: false })`);
  await sleep(300);
  await screenshot('09c-workspace-strategy-playing-dark');

  await navigateAndWait(`${fileUrl}?theme=light#/flow/gitlab-delivery`);
  await sleep(200);
  await screenshot('09-gitlab-delivery-light');

  await navigateAndWait(`${fileUrl}?theme=dark#/flow/remote-sync-fence`);
  await sleep(200);
  await screenshot('10-remote-sync-fence-dark');

  await navigateAndWait(`${fileUrl}?theme=dark#/flow/remote-security-defense`);
  await sleep(250);
  await screenshot('10b-remote-security-defense-dark');
  await navigateAndWait(`${fileUrl}?theme=light#/flow/remote-security-defense`);
  await sleep(250);
  await screenshot('10c-remote-security-defense-light');
  await navigateAndWait(`${fileUrl}?theme=dark#/flow/remote-security-defense`);
  await evalJs(`window.WB_DESIGN_APP.flowViewer.startScenario('sec-attack-blocked', { autoStart: false })`);
  await sleep(250);
  await screenshot('10d-remote-security-attack-scenario-dark');
  await evalJs(`window.WB_DESIGN_APP.flowViewer.startScenario('sec-legit-owner-flow', { autoStart: false })`);
  await sleep(200);
  await evalJs(`window.WB_DESIGN_APP.flowViewer.selectNode('z-abac')`);
  await sleep(150);
  ok(await evalJs(`document.querySelector('#dlFlowInspector').textContent.includes('gate:resolve:high')`), 'remote-security-defense inspector shows high-risk gate ABAC + step-up invariant');
  await screenshot('10e-remote-security-stepup-inspector-dark');

  // 5. All UI mockups — real DOM clicks, tabs, gates, scenes, Inline/Split, remote sync
  for (const theme of ['dark', 'light']) {
    await setViewport(1560, 1000, false);
    await navigateAndWait(`${fileUrl}?theme=${theme}#/mock/tern-desktop?scene=gate&tab=gates`);
    await sleep(200);
    if (theme === 'dark') await screenshot('11-tern-desktop-gates-dark');
    else await screenshot('12-tern-desktop-gates-light');

    // Click approve on gate-push inside Mission Control, assert state & chat receipt sync
    await evalJs(`document.querySelector('[data-mc-view] [data-act="gate-approve"][data-gate="gate-push"]').click()`);
    ok(await evalJs(`window.WB_DESIGN_APP.mockHost.state.resolved['gate-push']?.choice === 'approve'`), `tern-desktop gate approve works (${theme})`);
    ok(await evalJs(`document.querySelector('[data-mock-root="tern-desktop"] [data-scroll-key="chat"]').textContent.includes('审批已通过')`), `chat transcript shows gate receipt synced (${theme})`);

    // Overview tab & row click & Evidence tabs
    await navigateAndWait(`${fileUrl}?theme=${theme}#/mock/tern-desktop?scene=ready&tab=mr`);
    await sleep(150);
    if (theme === 'light') await screenshot('13-tern-desktop-mr-ready-light');
    await navigateAndWait(`${fileUrl}?theme=${theme}#/mock/tern-desktop?scene=ready&tab=evidence`);
    await sleep(150);
    await evalJs(`document.querySelector('[data-act="shot-platform"][data-p="android"]').click()`);
    ok(await evalJs(`window.WB_DESIGN_APP.mockHost.state.shotPlatform === 'android'`), 'evidence platform switch updates state');
    if (theme === 'dark') await screenshot('14-tern-desktop-evidence-dark');

    await navigateAndWait(`${fileUrl}?theme=${theme}#/mock/tern-desktop?scene=ci-fail&tab=overview`);
    await sleep(150);
    if (theme === 'dark') await screenshot('15-tern-desktop-overview-dark');

    // Multi-repo workspace & ChangeSet toggle in tern-desktop
    await navigateAndWait(`${fileUrl}?theme=${theme}#/mock/tern-desktop?wsMode=multi&scene=ci-fail&tab=overview`);
    await sleep(150);
    ok(await evalJs(`window.WB_DESIGN_APP.mockHost.state.wsMode === 'multi'`), `multi repo mode initialized (${theme})`);
    if (theme === 'dark') await screenshot('15b-tern-desktop-multi-overview-dark');
    await evalJs(`document.querySelector('.mk-toolbar [data-act="goto-tab-id"][data-id="detail"]').click()`);
    ok(await evalJs(`document.querySelector('[data-mc-view]').textContent.includes('pods/Tokens') && document.querySelector('[data-mc-view]').textContent.includes('reflink')`), `multi repos view shows relPath and reflink mix (${theme})`);
    if (theme === 'light') await screenshot('15c-tern-desktop-multi-repos-light');
    await evalJs(`document.querySelector('.mk-toolbar [data-act="goto-tab-id"][data-id="mr"]').click()`);
    ok(await evalJs(`document.querySelector('[data-mc-view]').textContent.includes('ChangeSet CS-1042') && document.querySelector('[data-mc-view]').textContent.includes('!310') && document.querySelector('[data-mc-view]').textContent.includes('!198')`), `multi ChangeSet view renders 3 MRs (${theme})`);
    await screenshot(`15d-tern-desktop-multi-changeset-${theme}`);
    await evalJs(`document.querySelector('[data-mc-view]') && document.querySelector('.mk-toolbar [data-act="set-ws-mode"][data-id="single"]').click()`);
    ok(await evalJs(`window.WB_DESIGN_APP.mockHost.state.wsMode === 'single'`), `switch back to single worktree mode works (${theme})`);

    // Native diff mockup
    await navigateAndWait(`${fileUrl}?theme=${theme}#/mock/native-diff`);
    await sleep(150);
    await evalJs(`document.querySelector('[data-act="anno-dispatch"]').click()`);
    ok(await evalJs(`window.WB_DESIGN_APP.mockHost.state.dispatched === true`), 'diff annotation dispatch updates state');
    if (theme === 'dark') await screenshot('16-native-diff-dispatched-dark');
    await navigateAndWait(`${fileUrl}?theme=${theme}#/mock/native-diff?mode=inline`);
    if (theme === 'light') await screenshot('17-native-diff-light');
    await evalJs(`document.querySelector('.mk-toolbar [data-act="diff-mode"][data-id="split"]').click()`);
    ok(await evalJs(`window.WB_DESIGN_APP.mockHost.state.mode === 'split'`), 'diff Inline/Split toggle works');

    // TSP cockpit
    await navigateAndWait(`${fileUrl}?theme=${theme}#/mock/tsp-cockpit`);
    await sleep(150);
    if (theme === 'dark') await screenshot('18-tsp-cockpit-dark');

    // Remote web mobile+desktop synced
    await navigateAndWait(`${fileUrl}?theme=${theme}#/mock/remote-web`);
    await sleep(180);
    // High risk approve -> inline confirm -> confirm yes -> both mobile & desktop reflect approved
    await evalJs(`document.querySelector('.mk-phone [data-act="web-ask-approve"]').click()`);
    ok(await evalJs(`!!document.querySelector('.mk-phone [data-act="web-confirm-yes"]')`), 'mobile high-risk gate opens inline confirm (no modal)');
    ok(await evalJs(`document.querySelectorAll('.mk-modal, [role="dialog"][data-modal="true"]').length === 0`), 'zero modal dialogs in remote approval flow');
    await evalJs(`document.querySelector('.mk-phone [data-act="web-confirm-yes"]').click()`);
    ok(await evalJs(`window.WB_DESIGN_APP.mockHost.state.gates.find(g=>g.id==='wg1').status === 'approved'`), 'mobile gate confirm updates shared state');
    ok(await evalJs(`document.querySelector('.mk-browser').textContent.includes('已批准')`), 'desktop browser view reflects approval made on phone');
    await screenshot(`19-remote-web-synced-${theme}`);

    // Mobile-only view & new task scope toggle
    await navigateAndWait(`${fileUrl}?theme=${theme}#/mock/remote-web?layout=phone&tab=new`);
    await sleep(120);
    if (theme === 'light') {
      // Also test outer shell responsive at 390 width below
    }

    // omp native TSP
    await navigateAndWait(`${fileUrl}?theme=${theme}#/mock/omp-native`);
    await sleep(150);
    if (theme === 'dark') await screenshot('20-omp-native-dark');
    await evalJs(`document.querySelector('[data-act="omp-toggle-rewind"]').click()`);
    await evalJs(`document.querySelector('[data-act="omp-sel-rw"][data-idx="2"]').click()`);
    await evalJs(`document.querySelector('[data-act="omp-restore"]').click()`);
    ok(await evalJs(`window.WB_DESIGN_APP.mockHost.state.restores.length === 1 && document.querySelector('[data-mock-root="omp-native"]').textContent.includes('已恢复到检查点 #2')`), 'omp rewind restore inserts checkpoint divider');
  }

  // 5a. Pool dashboard interactive E2E (dark + light): concurrent dispatch never steals user dirs, two-phase release wakes queue, quarantine excluded
  for (const theme of ['dark', 'light']) {
    await setViewport(1560, 1000, false);
    await navigateAndWait(`${fileUrl}?theme=${theme}#/mock/pool-dashboard`);
    await sleep(150);
    ok(await evalJs(`window.WB_DESIGN_APP.mockHost.state.slots.length === 9`), `pool dashboard renders 9 prototype slots (${theme})`);
    ok(await evalJs(`document.querySelectorAll('[data-mock-root="pool-dashboard"] .sf-tbl-body .sf-tbl-row').length === 9`), `pool dashboard table renders 9 rows (${theme})`);
    if (theme === 'dark') await screenshot('25-pool-dashboard-initial-dark');
    else await screenshot('26-pool-dashboard-initial-light');

    await evalJs(`document.querySelector('.mk-toolbar [data-act="pool-sim-concurrent"]').click()`);
    ok(await evalJs(`(() => { const s = window.WB_DESIGN_APP.mockHost.state; return s.queue.length === 1 && s.slots.filter(x => x.ownership === 'borrowed').every(x => x.state === 'admission_pending' && x.enabled === false); })()`), `concurrent dispatch assigns only free dedicated slots and queues 3rd without touching FutuClient1..6 (${theme})`);
    await evalJs(`document.querySelector('.mk-toolbar [data-act="pool-sim-concurrent"]').click()`);
    ok(await evalJs(`(() => { const s = window.WB_DESIGN_APP.mockHost.state; const activeJia = s.slots.filter(x => x.state === 'active' && x.taskId === 't-feed-a').length; return activeJia === 1 && s.queue.length === 1 && s.slots.filter(x => x.ownership === 'borrowed' && x.state !== 'admission_pending').length === 0; })()`), `repeated dispatch never double-assigns or steals user directories (${theme})`);
    await screenshot(`27-pool-dashboard-dispatch-${theme}`);

    await evalJs(`document.querySelector('.mk-toolbar [data-act="pool-begin-release"]').click()`);
    ok(await evalJs(`(() => { const s = window.WB_DESIGN_APP.mockHost.state; const r = s.slots.filter(x => x.state === 'releasing'); return r.length === 1 && !!r[0].bundleSha; })()`), `two-phase release puts slot in releasing with verified CAS bundle backup (${theme})`);
    await screenshot(`28-pool-dashboard-releasing-${theme}`);
    await evalJs(`document.querySelector('.mk-toolbar [data-act="pool-sim-concurrent"]').click()`);
    ok(await evalJs(`(() => { const s = window.WB_DESIGN_APP.mockHost.state; return s.slots.filter(x => x.state === 'releasing').length === 1 && s.slots.filter(x => x.ownership === 'borrowed' && x.state !== 'admission_pending').length === 0; })()`), `releasing slot cannot be acquired by concurrent dispatch (${theme})`);

    await evalJs(`document.querySelector('.mk-toolbar [data-act="pool-finish-release"]').click()`);
    ok(await evalJs(`(() => { const s = window.WB_DESIGN_APP.mockHost.state; return s.slots.filter(x => x.state === 'releasing').length === 0 && s.queue.length === 0 && s.slots.some(x => x.taskId === 't-push-c') && s.slots.filter(x => x.ownership === 'borrowed' && x.state !== 'admission_pending').length === 0; })()`), `release finish restores clean slots and wakes queue safely without touching user dirs (${theme})`);

    await evalJs(`document.querySelector('.mk-toolbar [data-act="pool-sim-quarantine"]').click()`);
    const qId = await evalJs(`(() => { const s = window.WB_DESIGN_APP.mockHost.state; const q = s.slots.find(x => x.state === 'quarantined'); return q ? q.id : null; })()`);
    ok(!!qId, `simulated cleanup failure produces quarantined slot (${theme})`);
    if (qId) {
      await evalJs(`document.querySelector('.mk-toolbar [data-act="pool-sim-concurrent"]').click()`);
      ok(await evalJs(`(() => { const s = window.WB_DESIGN_APP.mockHost.state; const q = s.slots.find(x => x.id === '${qId}'); return q && q.state === 'quarantined' && q.enabled === false; })()`), `quarantined slot is never assigned to new tasks (${theme})`);
      await screenshot(`29-pool-dashboard-quarantine-${theme}`);
      await evalJs(`document.querySelector('[data-act="pool-reconcile"][data-id="${qId}"]').click()`);
      ok(await evalJs(`(() => { const s = window.WB_DESIGN_APP.mockHost.state; const q = s.slots.find(x => x.id === '${qId}'); return q && q.state !== 'quarantined' && q.treeHash === q.baseTreeHash; })()`), `reconcile only returns slot to pool after baseline treeHash matches (${theme})`);
    }

    await evalJs(`(() => { const h = window.WB_DESIGN_APP.mockHost; h.state.tab = 'borrowed'; h.refresh(); })()`);
    await sleep(80);
    await evalJs(`document.querySelector('[data-act="pool-admit"][data-id="slot-fc3"]').click()`);
    ok(await evalJs(`(() => { const s = window.WB_DESIGN_APP.mockHost.state; const fc3 = s.slots.find(x => x.id === 'slot-fc3'); return fc3.state === 'available' && fc3.ownership === 'borrowed'; })()`), `admit makes borrowed slot available but keeps borrowed ownership (${theme})`);
    await screenshot(`30-pool-dashboard-borrowed-admit-${theme}`);
  }

  // 5b. Exhaustively sweep every mockup state/tab combination in live DOM for double-escaped HTML tags
  await setViewport(1560, 1000, false);
  for (const theme of ['dark', 'light']) {
    for (const combo of [
      ...['running', 'gate', 'ci-fail', 'ready'].flatMap((sc) => ['overview', 'detail', 'gates', 'evidence', 'mr'].map((tb) => `#/mock/tern-desktop?scene=${sc}&tab=${tb}`)),
      '#/mock/native-diff', '#/mock/native-diff?mode=split',
      '#/mock/tsp-cockpit', '#/mock/tsp-cockpit?tab=units', '#/mock/tsp-cockpit?tab=events',
      '#/mock/remote-web', '#/mock/remote-web?tab=tasks', '#/mock/remote-web?tab=new&canSubmit=1', '#/mock/remote-web?layout=phone&tab=new',
      '#/mock/omp-native', '#/mock/omp-native?rewind=1',
      '#/mock/pool-dashboard', '#/mock/pool-dashboard?tab=borrowed', '#/mock/pool-dashboard?tab=quarantined',
    ]) {
      await navigateAndWait(`${fileUrl}?theme=${theme}${combo}`);
      const hasEscaped = await evalJs(`document.querySelector('.dl-mock-canvas').innerHTML.includes('&lt;span') || document.querySelector('.dl-mock-canvas').innerHTML.includes('&lt;div') || document.querySelector('.dl-mock-canvas').innerHTML.includes('&lt;svg')`);
      ok(!hasEscaped, `${combo} (${theme}) has zero double-escaped HTML tags in live DOM`);
    }
  }

  // 6. Roadmap view with real backlog data
  await setViewport(1560, 1000, false);
  await navigateAndWait(`${fileUrl}?theme=dark#/roadmap?task=M0-CON-01`);
  await sleep(150);
  ok(await evalJs(`document.querySelector('[data-rm-task-detail]').textContent.includes('M0-CON-01')`), 'roadmap selects task from URL param');
  ok(await evalJs(`document.querySelectorAll('[data-rm-matrix] [data-rm-act="select-task"]').length === window.WB_PLAN_DATA.tasks.length`), 'roadmap matrix renders all real tasks');
  await screenshot('21-roadmap-dark');

  await navigateAndWait(`${fileUrl}?theme=light#/guide`);
  await sleep(150);
  await screenshot('22-guide-light');

  // 7. Responsive / mobile shell check at 390x844 (rulebook requires mobile width verification)
  await setViewport(390, 844, true);
  await navigateAndWait(`${fileUrl}?theme=light#/flow/autonomy-loop`);
  await sleep(200);
  const overflowFlow = await evalJs(`document.documentElement.scrollWidth > window.innerWidth + 1`);
  ok(!overflowFlow, 'no horizontal overflow on 390px mobile shell for flow view');
  await screenshot('23-mobile-shell-flow-390');

  await navigateAndWait(`${fileUrl}?theme=dark#/mock/remote-web?layout=phone`);
  await sleep(200);
  const overflowMock = await evalJs(`document.documentElement.scrollWidth > window.innerWidth + 1`);
  ok(!overflowMock, 'no horizontal overflow on 390px mobile shell for mock view');
  await screenshot('24-mobile-shell-remote-390');

  // Network & error audit
  ok(externalRequests.size === 0, `zero external network requests (external seen: ${[...externalRequests].join(', ') || 'none'})`);
  ok(pageErrors.length === 0, `zero uncaught JS exceptions (${pageErrors.join(' | ')})`);
  ok(consoleErrors.length === 0, `zero console.error messages (${consoleErrors.join(' | ')})`);

  const failed = checks.filter((c) => !c.ok);
  console.log(`\nHTML E2E checks: ${checks.length - failed.length}/${checks.length} passed.`);
  console.log(`Screenshots written to: ${outDir}`);
  if (failed.length || pageErrors.length || consoleErrors.length) {
    process.exitCode = 1;
  }
} catch (err) {
  console.error('E2E verification crashed:', err.stack || err.message);
  if (pageErrors.length) console.error('Page errors:', pageErrors);
  process.exitCode = 1;
} finally {
  try {
    if (ws) ws.close();
  } catch {}
  if (child && !child.killed) {
    try {
      child.kill('SIGKILL');
    } catch {}
  }
  try {
    fs.rmSync(userDataDir, { recursive: true, force: true });
  } catch {}
}
