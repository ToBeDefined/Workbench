// Real AppKit pixel verification for the seven Workstation color palettes (3 light + 4 dark),
// plus cross-instance persistence via the isolated theme storage file.
import { open, test } from "nsh/test";

const SHOTS = (process.env as Record<string, string>).WORKSTATION_NSH_THEME_SHOTS || "/tmp/workstation-theme-shots";

test("01 seven theme presets (light skins + dark skins) switch live in NSH", async () => {
  const app = await open("..", { width: 1480, height: 940, colorScheme: "dark" });
  await app.waitFor("id:btn-new-task", { timeout: 20_000 });
  await app.waitFor("id:btn-theme-picker", { timeout: 10_000 });
  await app.waitFor("text:/发布 v2.4 支付网关分支/", { timeout: 20_000 });
  await app.press("text:/发布 v2.4 支付网关分支/");
  await app.waitFor("id:tab-session", { timeout: 10_000 });
  await app.wait(400);

  // Open picker on default dark first to capture the light-skin group at the top of the list.
  await app.press("id:btn-theme-picker");
  await app.waitFor("id:modal-theme", { timeout: 5000 });
  await app.wait(350);
  await app.screenshot(`${SHOTS}/theme-00-picker-modal.png`);
  await app.press("id:theme-preset-glacier");
  await app.waitFor("id:btn-theme-picker", { timeout: 10_000 });
  await app.wait(400);

  const presets: Array<[string, string]> = [
    ["porcelain", "theme-07-porcelain.png"],
    ["ivory", "theme-09-ivory.png"],
    ["frost", "theme-10-frost.png"],
    ["glacier", "theme-01-glacier.png"],
    ["monochrome", "theme-02-monochrome.png"],
    ["copper", "theme-03-copper.png"],
    ["violet", "theme-04-violet.png"],
  ];
  for (const [id, file] of presets) {
    await app.press("id:btn-theme-picker");
    await app.waitFor("id:modal-theme", { timeout: 5000 });
    await app.press(`id:theme-preset-${id}`);
    await app.waitFor("id:btn-theme-picker", { timeout: 10_000 });
    await app.wait(600);
    await app.screenshot(`${SHOTS}/${file}`);

    if (id === "porcelain") {
      // Verify native DiffView + tokens under Appearance::Light in white skin.
      await app.press("id:tab-changes");
      await app.waitFor("id:nsh-diff-view", { timeout: 10_000 });
      await app.wait(600);
      await app.screenshot(`${SHOTS}/theme-08-porcelain-diff.png`);
      await app.press("id:tab-session");
      await app.waitFor("id:tab-session", { timeout: 10_000 });
      await app.wait(250);
    }

    if (id === "frost") {
      await app.press("id:btn-theme-picker");
      await app.waitFor("id:modal-theme", { timeout: 5000 });
      await app.waitFor("text:当前主题：霜白曜石", { timeout: 5000 });
      await app.wait(350);
      await app.screenshot(`${SHOTS}/theme-11-picker-light-modal.png`);
      await app.press("id:theme-preset-frost");
      await app.waitFor("id:btn-theme-picker", { timeout: 10_000 });
      await app.wait(300);
    }
  }
}, 90_000);

test("02 selected theme persists into a fresh app instance and resets cleanly", async () => {
  const app = await open("..", { width: 1480, height: 940, colorScheme: "dark" });
  await app.waitFor("id:btn-new-task", { timeout: 20_000 });
  await app.waitFor("id:nav-util-settings", { timeout: 10_000 });
  await app.press("id:nav-util-settings");
  await app.waitFor("id:settings-nav-appearance", { timeout: 10_000 });
  await app.press("id:settings-nav-appearance");
  await app.waitFor("text:当前主题：星云紫晶", { timeout: 10_000 });
  await app.wait(500);
  await app.screenshot(`${SHOTS}/theme-05-persisted-violet-relaunch.png`);

  await app.press("id:theme-preset-glacier");
  await app.waitFor("text:当前主题：冰川青蓝", { timeout: 10_000 });
  await app.wait(500);
  await app.screenshot(`${SHOTS}/theme-06-settings-glacier.png`);
}, 60_000);
