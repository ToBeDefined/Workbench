import { expect, open, test } from "nsh/test";

test("nsh desktop shell mounts and renders task-first chrome offline", async () => {
  const app = await open(".", { width: 1440, height: 920, colorScheme: "dark" });
  await app.waitFor("text:Workstation", { timeout: 10_000 });
  await app.waitFor("id:btn-new-task", { timeout: 5_000 });
  expect(app.shows("Workstation")).toBe(true);
});
