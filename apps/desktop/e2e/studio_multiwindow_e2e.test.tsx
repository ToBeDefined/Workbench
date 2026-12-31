// Multi-window Studio modal ownership isolation on real AppKit windows + real workstation-server.
// Keeps BOTH main window and detached window on Workflow Studio simultaneously (duplicate test_ids),
// then scopes selector chains by descendant `>>` to prove owner_window_id ModalHost isolation.

import { expect, open, test } from "nsh/test";

const ENV = process.env as Record<string, string>;
const SHOTS = ENV.WORKSTATION_NSH_SHOTS || "/tmp/workstation-nsh-gallery";
const DET_ROOT = "id:studio-detached-window-root";

async function waitUntil(cond: () => boolean, timeoutMs: number, label: string): Promise<void> {
  const start = Date.now();
  while (Date.now() - start < timeoutMs) {
    if (cond()) return;
    await new Promise((r) => setTimeout(r, 200));
  }
  throw new Error(`waitUntil timed out: ${label}`);
}

test("detached Studio window owns its modal while main window also shows Studio without leaking it", async () => {
  const app = await open("..", { width: 1560, height: 980, colorScheme: "dark" });
  await app.waitFor("id:nav-util-workflow_studio", { timeout: 20_000 });
  await app.press("id:nav-util-workflow_studio");
  await app.waitFor("id:studio-tpl-card-wft-builtin-ios-feature", { timeout: 20_000 });
  await app.press("id:studio-tpl-card-wft-builtin-ios-feature");
  await app.waitFor("id:studio-node-impl", { timeout: 15_000 });
  await app.wait(600);

  // Open detached Studio window; main window stays on Studio so both have Studio controls mounted.
  await app.press("id:btn-studio-detach-window");
  await waitUntil(() => app.window("nsh-detached-studio").state() !== null, 15_000, "detached studio window opened");
  await app.wait(1500);
  expect(app.windowIds()).toContain("nsh-detached-studio");
  expect(app.shows(`${DET_ROOT} >> id:btn-studio-open-launch`)).toBe(true);

  // Press launch button strictly inside detached window root via descendant selector.
  await app.press(`${DET_ROOT} >> id:btn-studio-open-launch`);
  await app.wait(1000);

  // Global modal container count == 1 AND inside detached root count == 1 => main window renders 0 copies.
  expect(app.count("id:modal-studio-launch")).toBe(1);
  expect(app.count(`${DET_ROOT} >> id:modal-studio-launch`)).toBe(1);
  expect(app.shows(`${DET_ROOT} >> id:modal-studio-launch`)).toBe(true);
  console.log("MULTI_WINDOW_MODAL_ISOLATION_OK total=1 in_detached=1");

  const detWin = app.window("nsh-detached-studio");
  const mainWin = app.window("main");
  await detWin.screenshot(`${SHOTS}/36-studio-detached-modal-owner.png`);
  await mainWin.screenshot(`${SHOTS}/37-studio-main-no-detached-modal.png`);

  // Cancel button inside detached modal closes it cleanly and its ModalHost unmounts it.
  await app.press(`${DET_ROOT} >> id:studio-launch-cancel`);
  await waitUntil(() => app.count("id:modal-studio-launch") === 0, 10_000, "detached modal closes via its own cancel button");

  // Close detached window cleanly.
  await detWin.pressClose();
  await waitUntil(() => app.window("nsh-detached-studio").state() === null, 10_000, "detached studio window closed");
  expect(app.windowIds()).not.toContain("nsh-detached-studio");
});
