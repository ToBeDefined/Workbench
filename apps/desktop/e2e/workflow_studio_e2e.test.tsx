// Workflow Studio end-to-end on real AppKit host + real workstation-server (no model calls, no WebView).
// Covers template library -> blueprint editing -> cycle guard -> save-as v1 -> publish v2 ->
// history diff & rollback publish v3 -> launch custom DAG task to done -> instance canvas apply
// (Continue-after-Done) -> preflight report view.

import { expect, open, test } from "nsh/test";

const ENV = process.env as Record<string, string>;
const SHOTS = ENV.WORKSTATION_NSH_SHOTS || "/tmp/workstation-nsh-gallery";
const WORK_DIR = ENV.WORKSTATION_NSH_STUDIO_WORK || "/tmp";

async function waitUntil(cond: () => boolean, timeoutMs: number, label: string): Promise<void> {
  const start = Date.now();
  while (Date.now() - start < timeoutMs) {
    if (cond()) return;
    await new Promise((r) => setTimeout(r, 200));
  }
  throw new Error(`waitUntil timed out: ${label}`);
}

async function fillInputExact(app: any, selector: string, text: string): Promise<void> {
  for (let attempt = 0; attempt < 3; attempt++) {
    await app.clear(selector);
    await app.paste(selector, { text });
    const got = app.value(selector);
    if (got === text) return;
    await app.wait(120);
  }
  throw new Error(`fillInputExact failed for ${selector}: expected ${JSON.stringify(text)}, got ${JSON.stringify(app.value(selector))}`);
}

test("workflow studio: template CRUD/versioning + canvas orchestration + instance apply E2E", async () => {
  const app = await open("..", { width: 1560, height: 980, colorScheme: "dark" });

  // 1. Open Workflow Studio from sidebar utility navigation.
  await app.waitFor("id:nav-util-workflow_studio", { timeout: 20_000 });
  await app.press("id:nav-util-workflow_studio");
  await app.waitFor("id:studio-tpl-card-wft-builtin-delivery", { timeout: 20_000 });
  await app.waitFor("id:studio-tpl-card-wft-builtin-ios-feature", { timeout: 15_000 });
  await app.wait(500);
  await app.screenshot(`${SHOTS}/22-studio-template-library.png`);

  // 2. Load iOS builtin template onto native canvas and auto-layout.
  await app.press("id:studio-tpl-card-wft-builtin-ios-feature");
  await app.waitFor("id:studio-node-impl", { timeout: 15_000 });
  await app.waitFor("id:studio-node-ios_ui_verify", { timeout: 10_000 });
  await app.press("id:btn-studio-auto-layout");
  await app.wait(500);
  await app.screenshot(`${SHOTS}/23-studio-ios-template-canvas.png`);

  // 3. Cycle connection attempt via ports -> rejected with visible reason, graph stays DAG.
  await app.press("id:studio-port-out-ios_ui_verify");
  await app.waitFor("text:连线模式", { timeout: 8_000 });
  await app.press("id:studio-node-impl");
  await app.waitFor("text:/循环依赖/", { timeout: 8_000 });
  await app.wait(300);
  await app.screenshot(`${SHOTS}/24-studio-cycle-rejected-toast.png`);
  if (app.shows("连线模式")) {
    await app.press("id:studio-cancel-connect");
    await app.wait(200);
  }

  // 4. Create fresh blueprint and convert nodes to deterministic command nodes.
  await app.press("id:studio-new-template-btn");
  await app.waitFor("text:存在未保存的画布更改", { timeout: 4_000 }).catch(() => {});
  if (app.shows("存在未保存的画布更改")) {
    await app.press("id:studio-discard-confirm");
  }
  await app.waitFor("id:studio-node-impl", { timeout: 10_000 });
  await app.wait(300);

  await app.press("id:studio-node-impl");
  await app.waitFor("id:studio-kind-command", { timeout: 8_000 });
  await app.press("id:studio-kind-command");
  await app.wait(200);
  await fillInputExact(app, "id:studio-ins-title", "生成基础文件");
  await fillInputExact(app, "id:studio-ins-command", `echo hello > ${WORK_DIR}/studio_impl.txt`);
  await app.wait(200);

  await app.press("id:studio-node-verify");
  await app.wait(200);
  await fillInputExact(app, "id:studio-ins-title", "独立产物验收");
  await fillInputExact(app, "id:studio-ins-command", `test -f ${WORK_DIR}/studio_impl.txt`);
  await app.wait(200);

  // Positive branch connect: add cmd after impl, then wire cmd -> verify via ports.
  await app.press("id:studio-node-impl");
  await app.wait(150);
  await app.press("id:studio-add-command");
  await app.waitFor("id:studio-node-cmd", { timeout: 8_000 });
  await app.press("id:studio-port-out-cmd");
  await app.waitFor("text:连线模式", { timeout: 5_000 });
  await app.press("id:studio-port-in-verify");
  await app.waitFor("text:依赖 2", { timeout: 8_000 });

  await app.press("id:studio-node-cmd");
  await app.wait(200);
  await fillInputExact(app, "id:studio-ins-title", "并行生成模块");
  await fillInputExact(app, "id:studio-ins-command", `echo cmd > ${WORK_DIR}/cmd.txt`);
  await app.press("id:studio-node-verify");
  await app.wait(200);
  await fillInputExact(app, "id:studio-ins-command", `test -f ${WORK_DIR}/studio_impl.txt && test -f ${WORK_DIR}/cmd.txt`);
  await app.press("id:btn-studio-auto-layout");
  await app.wait(500);
  expect(app.shows("命令验证")).toBe(true);
  await app.screenshot(`${SHOTS}/25-studio-custom-blueprint-editing.png`);

  // 5. Save as my template -> publish v1 on real server.
  await app.press("id:btn-studio-save-draft");
  await app.waitFor("id:studio-input-save-name", { timeout: 10_000 });
  await fillInputExact(app, "id:studio-input-save-name", "自定义E2E流水线");
  await fillInputExact(app, "id:studio-input-save-tags", "E2E, 自定义编排");
  await app.wait(300);
  await app.screenshot(`${SHOTS}/26-studio-save-as-modal.png`);
  await app.press("id:studio-confirm-save-as");
  await app.waitFor("text:已发布 v1", { timeout: 15_000 });
  await app.wait(500);
  await app.screenshot(`${SHOTS}/27-studio-published-v1.png`);

  // 6. Add gate node -> publish v2 with note.
  await app.press("id:studio-add-gate");
  await app.wait(400);
  await app.press("id:btn-studio-publish");
  await app.waitFor("id:studio-input-publish-note", { timeout: 10_000 });
  await fillInputExact(app, "id:studio-input-publish-note", "新增发布前人工审批门禁节点");
  await app.wait(300);
  await app.screenshot(`${SHOTS}/28-studio-publish-v2-modal.png`);
  await app.press("id:studio-confirm-publish");
  await app.waitFor("text:已发布 v2", { timeout: 15_000 });

  // 7. History diff & rollback publish (v1 -> v3).
  await app.press("id:btn-studio-history-tab");
  await app.waitFor("id:studio-tpl-version-1", { timeout: 10_000 });
  await app.waitFor("id:studio-tpl-version-2", { timeout: 8_000 });
  await app.press("id:studio-tpl-ver-diff-1");
  await app.waitFor("text:/当前画布差异/", { timeout: 10_000 });
  await app.wait(400);
  await app.screenshot(`${SHOTS}/29-studio-history-version-diff.png`);

  await app.press("id:studio-tpl-ver-rb-1");
  await app.waitFor("text:已发布 v3", { timeout: 15_000 });
  await app.wait(400);
  await app.screenshot(`${SHOTS}/30-studio-after-rollback-v3.png`);

  // 8. Launch new workflow task directly from canvas graph.
  await app.press("id:btn-studio-open-launch");
  await app.waitFor("id:studio-launch-goal", { timeout: 10_000 });
  await fillInputExact(app, "id:studio-launch-goal", "E2E 自定义编排蓝图实例化验收目标");
  await fillInputExact(app, "id:studio-launch-cwd", WORK_DIR);
  await fillInputExact(app, "id:studio-launch-verify", "true");
  await app.wait(300);
  await app.screenshot(`${SHOTS}/31-studio-launch-modal.png`);
  await app.press("id:studio-confirm-launch");

  // Lands on the new task's DAG view and executes all 3 command nodes to done.
  await app.waitFor("id:btn-dag-open-studio", { timeout: 20_000 });
  await waitUntil(
    () => app.texts().filter((t: string) => t === "已完成").length >= 3,
    25_000,
    "all 3 command nodes of the launched custom DAG reach done",
  );
  await app.wait(600);
  await app.screenshot(`${SHOTS}/32-studio-launched-dag-done.png`);

  // 9. Open instance canvas from DAG page; verify done nodes & green completed paths on canvas.
  await app.press("id:btn-dag-open-studio");
  await app.waitFor("id:studio-node-cmd", { timeout: 15_000 });
  await app.waitFor("id:studio-node-verify", { timeout: 10_000 });
  await waitUntil(
    () => app.texts().filter((t: string) => t === "已完成").length >= 3,
    15_000,
    "instance Studio canvas shows done statuses for all existing nodes",
  );
  await app.wait(500);
  await app.screenshot(`${SHOTS}/33-studio-instance-canvas-done.png`);

  // 10. Continue-after-Done via instance canvas: add tail node and apply & run atomically.
  await app.press("id:studio-node-verify");
  await app.wait(200);
  await app.press("id:studio-add-command");
  await app.waitFor("id:studio-node-cmd_2", { timeout: 10_000 });
  await app.wait(250);
  await fillInputExact(app, "id:studio-ins-command", `echo appended > ${WORK_DIR}/appended.txt`);
  await app.wait(200);
  await app.press("id:btn-studio-apply-run");
  await app.waitFor("text:图 v2 · 在线实例", { timeout: 20_000 });
  await waitUntil(
    () => app.texts().filter((t: string) => t === "已完成").length >= 4,
    25_000,
    "appended node cmd_2 reaches done on instance canvas while prior done nodes stay done",
  );
  await app.wait(800);
  await app.screenshot(`${SHOTS}/34-studio-instance-continue-after-done.png`);

  // 11. Preflight tab overview screenshot on the current instance graph.
  await app.press("id:studio-right-tab-check");
  await app.waitFor("text:工作流预检报告", { timeout: 10_000 });
  await app.wait(400);
  await app.screenshot(`${SHOTS}/35-studio-preflight-check-tab.png`);
}, 150_000);
