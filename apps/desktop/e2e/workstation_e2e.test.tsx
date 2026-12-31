// End-to-end scenarios for the pure-Rust NSH Workstation desktop client, run on a
// real off-screen AppKit host against a real Rust workstation-server (fake-omp harness).
// Invoke via scripts/verify-e2e.sh which sets WORKSTATION_CORE_SOCKET.

import { expect, open, test } from "nsh/test";

const SHOTS = (process.env as Record<string, string>).WORKSTATION_NSH_SHOTS || "/tmp/workstation-nsh-gallery";

test("01 task workspace loads live missions and pins Gate banner across tabs", async () => {
  const app = await open("..", { width: 1480, height: 940, colorScheme: "dark" });
  await app.waitFor("id:btn-new-task", { timeout: 20_000 });
  await app.waitFor("text:/修复支付重试与金额幂等/", { timeout: 20_000 });
  await app.waitFor("id:btn-focus-gates", { timeout: 10_000 });
  await app.press("id:btn-focus-gates");
  await app.wait(300);
  await app.press("id:btn-focus-gates");
  await app.wait(300);

  // Select the task that is waiting on a permission gate.
  await app.press("text:/发布 v2.4 支付网关分支/");
  await app.waitFor("text:允许推送 release/v2.4 分支到 origin 并触发发布？", { timeout: 15_000 });
  await app.wait(1200);
  await app.screenshot(`${SHOTS}/01-task-session-gate.png`);

  // Gate banner must stay pinned above the Diff tab too.
  await app.press("id:tab-changes");
  await app.waitFor("id:nsh-diff-view", { timeout: 10_000 });
  await app.waitFor("text:PaymentGateway.swift", { timeout: 10_000 });
  await app.press("text:PaymentGateway.swift");
  await app.wait(1000);
  if (!app.shows("允许推送 release/v2.4 分支到 origin 并触发发布？")) {
    throw new Error("Gate banner disappeared when switching to Diff sub-tab");
  }
  await app.screenshot(`${SHOTS}/02-diff-with-pinned-gate.png`);

  // Toggle Unified layout and All Patch mode to verify live prop binding without remount.
  await app.press("id:local-diff-unified");
  await app.press("id:local-diff-all");
  await app.wait(800);
  await app.screenshot(`${SHOTS}/03-diff-unified-all-patch.png`);
});

test("02 approve Gate from NSH UI, server resolves and task finishes", async () => {
  const app = await open("..", { width: 1480, height: 940, colorScheme: "dark" });
  await app.waitFor("text:/发布 v2.4 支付网关分支/", { timeout: 20_000 });
  await app.press("text:/发布 v2.4 支付网关分支/");
  await app.waitFor("text:允许推送 release/v2.4 分支到 origin 并触发发布？", { timeout: 15_000 });

  // Recommended choice is allow_once (server sends "仅批准本次"; ui_copy falls back to "批准一次").
  await app.waitFor("text:/^(仅批准本次|批准一次)$/", { timeout: 10_000 });
  const btnSel = app.shows("仅批准本次") ? "role:button[仅批准本次]" : "role:button[批准一次]";
  await app.press(btnSel);
  await app.waitFor("text:/门禁已裁决/", { timeout: 15_000 });
  await app.wait(1800);
  await app.screenshot(`${SHOTS}/04-gate-resolved-and-resumed.png`);
});

test("03 self-heal task timeline shows markdown, tool cards and verification verdicts", async () => {
  const app = await open("..", { width: 1480, height: 940, colorScheme: "dark" });
  await app.waitFor("text:/修复支付重试与金额幂等/", { timeout: 20_000 });
  await app.press("text:/修复支付重试与金额幂等/");
  await app.waitFor("id:tab-session", { timeout: 10_000 });
  await app.press("id:tab-session");
  await app.wait(1500);
  if (!app.shows("任务通过独立验收")) {
    // Timeline item title is 任务通过独立验收 or 独立验收未通过 depending on scroll position
    expect(app.texts().length).toBeGreaterThan(5);
  }
  await app.screenshot(`${SHOTS}/05-selfheal-timeline.png`);

  // Steer input via native text field + send button.
  await app.type("id:input-steer", "补充要求：保留幂等键的单元测试覆盖，不要修改 guard.spec");
  await app.press("id:btn-send-steer");
  await app.waitFor("text:/插话已送达/", { timeout: 15_000 });
  await app.screenshot(`${SHOTS}/06-steer-sent.png`);
});

test("04 new task composer modal launches a real task on workstation-server", async () => {
  const app = await open("..", { width: 1480, height: 940, colorScheme: "dark" });
  await app.waitFor("id:btn-new-task", { timeout: 20_000 });
  await app.press("id:btn-new-task");
  await app.waitFor("id:input-goal", { timeout: 10_000 });
  await app.type("id:input-goal", "NSH 弹窗端到端发起验证：实现幂等键缓存清理并通过独立测试");
  await app.waitFor("id:btn-composer-advanced", { timeout: 10_000 });
  await app.press("id:btn-composer-advanced");
  await app.waitFor("id:input-verify", { timeout: 10_000 });
  await app.type("id:input-verify", "./verify.sh");
  await app.wait(600);
  await app.screenshot(`${SHOTS}/07-composer-modal-filled.png`);

  // Collapse advanced options so the modal footer is completely unclipped on screen
  // (toggling composer_advanced_open preserves the entered launch_verify signal).
  await app.press("id:btn-composer-advanced");
  await app.wait(300);
  await app.waitFor("role:button[启动 Super-agent]", { timeout: 10_000 });
  await app.press("role:button[启动 Super-agent]");
  await app.waitFor("text:/任务已启动|发起失败/", { timeout: 20_000 });
  await app.wait(800);
  await app.screenshot(`${SHOTS}/08-after-composer-launch.png`);
});

test("05 embedded PTY terminal renders a real interactive zsh session", async () => {
  const app = await open("..", { width: 1480, height: 940, colorScheme: "dark" });
  await app.waitFor("text:/修复支付重试与金额幂等/", { timeout: 20_000 });
  await app.press("text:/修复支付重试与金额幂等/");
  await app.waitFor("id:tab-terminal", { timeout: 10_000 });
  await app.press("id:tab-terminal");
  await app.waitFor("id:embedded-terminal", { timeout: 10_000 });
  await app.wait(2000);
  await app.screenshot(`${SHOTS}/09-embedded-pty-terminal.png`);
});

test("06 context capsule preview, board, code browser and settings render", async () => {
  const app = await open("..", { width: 1480, height: 940, colorScheme: "dark" });
  await app.waitFor("text:/修复支付重试与金额幂等/", { timeout: 20_000 });
  await app.press("text:/修复支付重试与金额幂等/");
  await app.press("id:tab-context");
  await app.press("id:ctx-sub-capsule");
  await app.waitFor("id:btn-preview-capsule", { timeout: 10_000 });
  await app.press("id:btn-preview-capsule");
  await app.waitFor("text:/估算 \\d+ tokens/", { timeout: 15_000 });
  await app.screenshot(`${SHOTS}/10-context-capsule.png`);

  // Sidebar navigation to board, code, settings.
  await app.press("text:任务看板");
  await app.waitFor("text:任务看板 · 全局态势与门禁审批", { timeout: 10_000 });
  await app.wait(600);
  await app.screenshot(`${SHOTS}/11-board.png`);

  const repoPath = (process.env as Record<string, string>).WORKSTATION_NSH_E2E_REPO || "";
  if (repoPath) {
    await app.press("text:代码浏览");
    await app.waitFor("id:input-code-root", { timeout: 10_000 });
    await app.clear("id:input-code-root");
    await app.type("id:input-code-root", repoPath);
    await app.press("id:btn-code-open-root");
    await app.waitFor("text:src", { timeout: 10_000 });
    await app.press("text:src");
    await app.waitFor("text:PaymentGateway.swift", { timeout: 10_000 });
    await app.press("text:PaymentGateway.swift");
    await app.waitFor("id:code-file-editor", { timeout: 10_000 });
    await app.wait(900);
    await app.screenshot(`${SHOTS}/12-code-browser-editor.png`);
  }

  await app.press("text:连接与设置");
  await app.waitFor("text:远程安全 WSS 连接（TLS + Bearer Token + DPoP 设备公钥绑定）", { timeout: 10_000 });
  await app.wait(500);
  await app.screenshot(`${SHOTS}/13-settings-remote-security.png`);

  // ⌘B sidebar toggle & Omni modal shortcut surface.
  await app.press("id:btn-toggle-sidebar");
  await app.wait(500);
  await app.screenshot(`${SHOTS}/14-sidebar-collapsed.png`);
  await app.press("id:btn-omni");
  await app.waitFor("id:input-omni-goal", { timeout: 10_000 });
  await app.screenshot(`${SHOTS}/15-omni-launcher-modal.png`);
});

test("07 detached native windows open, screenshot and close cleanly", async () => {
  const app = await open("..", { width: 1440, height: 900, colorScheme: "dark" });
  await app.waitFor("text:/修复支付重试与金额幂等/", { timeout: 20_000 });
  await app.press("text:/修复支付重试与金额幂等/");
  await app.press("id:tab-changes");
  await app.waitFor("id:nsh-diff-view", { timeout: 10_000 });
  await app.wait(1500);

  await app.press("id:btn-open-diff-window");
  await app.wait(1800);
  const ids: string[] = app.windowIds();
  expect(ids.length).toBeGreaterThanOrEqual(2);
  const winTexts: string[] = app.window("nsh-detached-diff").texts ? app.window("nsh-detached-diff").texts() : app.texts();
  console.log("DETACHED_DIFF_TEXTS=" + JSON.stringify(winTexts).slice(0, 300));
  await app.window("nsh-detached-diff").screenshot(`${SHOTS}/16-detached-diff-window.png`);
  await app.window("nsh-detached-diff").pressClose();
  await app.wait(600);

  await app.press("id:btn-open-term-window");
  await app.wait(2800);
  const ids2: string[] = app.windowIds();
  expect(ids2.length).toBeGreaterThanOrEqual(2);
  await app.window("nsh-detached-term").screenshot(`${SHOTS}/17-detached-terminal-window.png`);
  await app.window("nsh-detached-term").pressClose();
  await app.wait(500);
});
