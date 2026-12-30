// Real AppKit pixel verification for the four Workbench color palettes, plus
// cross-instance persistence via the isolated theme storage file.
import { open, test } from "nsh/test";

const SHOTS = (process.env as Record<string, string>).WB_NSH_THEME_SHOTS || "/tmp/wb-theme-shots";

test("01 four theme presets switch live in NSH and produce pixel screenshots", async () => {
  const app = await open("..", { width: 1480, height: 940, colorScheme: "dark" });
  await app.waitFor("id:btn-new-task", { timeout: 20_000 });
  await app.waitFor("id:btn-theme-picker", { timeout: 10_000 });
  await app.waitFor("text:/发布 v2.4 支付网关分支/", { timeout: 20_000 });
  await app.press("text:/发布 v2.4 支付网关分支/");
  await app.waitFor("id:tab-session", { timeout: 10_000 });
  await app.wait(400);

  const presets: Array<[string, string]> = [
    ["glacier", "theme-01-glacier.png"],
    ["monochrome", "theme-02-monochrome.png"],
    ["copper", "theme-03-copper.png"],
    ["violet", "theme-04-violet.png"],
  ];
  for (const [id, file] of presets) {
    await app.press("id:btn-theme-picker");
    await app.waitFor("id:modal-theme", { timeout: 5000 });
    if (id === "glacier") {
      await app.wait(300);
      await app.screenshot(`${SHOTS}/theme-00-picker-modal.png`);
    }
    await app.press(`id:theme-preset-${id}`);
    // Theme switch remounts the root view tree; wait for the fresh remounted chrome.
    await app.waitFor("id:btn-theme-picker", { timeout: 10_000 });
    await app.wait(600);
    await app.screenshot(`${SHOTS}/${file}`);
  }
});

test("02 selected theme persists into a fresh app instance and resets cleanly", async () => {
  const app = await open("..", { width: 1480, height: 940, colorScheme: "dark" });
  await app.waitFor("id:btn-new-task", { timeout: 20_000 });
  await app.press("text:连接与设置");
  await app.waitFor("text:当前主题：星云紫晶", { timeout: 10_000 });
  await app.wait(500);
  await app.screenshot(`${SHOTS}/theme-05-persisted-violet-relaunch.png`);

  await app.press("id:theme-preset-glacier");
  await app.waitFor("text:当前主题：冰川青蓝", { timeout: 10_000 });
  await app.wait(500);
  await app.screenshot(`${SHOTS}/theme-06-settings-glacier.png`);
});
