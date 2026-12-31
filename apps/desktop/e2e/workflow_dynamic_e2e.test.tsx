// Dynamic DAG workflow E2E on real AppKit host + real workstation-server (no model calls).
// Verifies online add node modal -> server mutation + auto-run to done in shared workspace
// -> bypass remove with preview modal -> retry node from card button.

import { expect, open, test } from "nsh/test";

const SHOTS = (process.env as Record<string, string>).WORKSTATION_NSH_SHOTS || "/tmp/workstation-nsh-gallery";

async function waitUntil(cond: () => boolean, timeoutMs: number, label: string): Promise<void> {
  const start = Date.now();
  while (Date.now() - start < timeoutMs) {
    if (cond()) return;
    await new Promise((r) => setTimeout(r, 200));
  }
  throw new Error(`waitUntil timed out: ${label}`);
}

test("dynamic workflow DAG: add node -> auto execute to done -> bypass remove -> retry done node", async () => {
  const app = await open("..", { width: 1480, height: 940, colorScheme: "dark" });
  await app.waitFor("text:/动态 DAG 编排演示/", { timeout: 20_000 });
  await app.press("text:/动态 DAG 编排演示/");
  await app.waitFor("id:tab-context", { timeout: 15_000 });
  await app.press("id:tab-context");
  await app.waitFor("id:ctx-sub-dag", { timeout: 10_000 });
  await app.press("id:ctx-sub-dag");

  await app.waitFor("text:基础模块实现", { timeout: 15_000 });
  await app.waitFor("text:独立产物验收", { timeout: 10_000 });
  await app.waitFor("id:btn-wf-add-node", { timeout: 10_000 });
  await app.wait(500);

  // 1. Add node via modal; default tail preset wires it after leaf node(s) of DAG.
  await app.press("id:btn-wf-add-node");
  await app.waitFor("id:input-wf-node-id", { timeout: 10_000 });
  await app.type("id:input-wf-node-id", "dyn_check");
  await app.type("id:input-wf-node-title", "动态补充验收脚本");
  await app.type("id:input-wf-node-command", "test -f base.txt && echo dyn_ok > dynamic_ok.txt");
  await app.wait(400);
  await app.screenshot(`${SHOTS}/18-dynamic-wf-add-modal.png`);
  await app.press("id:btn-wf-save-node");

  await app.waitFor("text:动态补充验收脚本", { timeout: 15_000 });
  await waitUntil(
    () => app.texts().filter((t: string) => t === "已完成").length >= 3,
    20_000,
    "all 3 nodes (impl, verify, appended dyn_check) reach done without re-running prior done nodes",
  );
  await app.wait(600);
  await app.screenshot(`${SHOTS}/19-dynamic-wf-after-add-done.png`);

  // 2. Remove dynamically added node via bypass preview modal.
  await app.press("id:wf-remove-dyn_check");
  await app.waitFor("text:确认移除工作流节点", { timeout: 10_000 });
  await app.wait(400);
  await app.screenshot(`${SHOTS}/20-dynamic-wf-remove-preview.png`);
  await app.press("id:btn-wf-confirm-remove");

  await waitUntil(
    () => !app.shows("动态补充验收脚本"),
    15_000,
    "removed node card disappears from DAG",
  );

  // 3. Retry remaining done node impl -> attempt increments to 2 while removed node stays gone.
  await app.press("id:wf-retry-impl");
  await app.waitFor("text:尝试 2", { timeout: 15_000 });
  await app.wait(1800);
  await app.screenshot(`${SHOTS}/21-dynamic-wf-after-remove-and-retry.png`);
  expect(app.shows("动态补充验收脚本")).toBe(false);
});
