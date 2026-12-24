import { readFileSync } from "node:fs";
import { expect, test, type Page } from "@playwright/test";
import { calls, mockTauri } from "./support/tauri";

// A-a (the orchestrator's live test): opening from the tray showed a blank dark window for 1-2 s.
// The core shows the main window only once the UI says it has painted (main_window_ready), and the
// very first paint is already the theme's ground, before any app script or style loads.

// The ground the loaded page shows is the surface token: read from tokens.css, so index.html's own
// copy of it cannot drift from the theme.
const TOKENS = readFileSync(new URL("../src/design/tokens.css", import.meta.url), "utf8");
const surface = (from: string) => /--w-surface:\s*([^;]+);/.exec(TOKENS.slice(TOKENS.indexOf(from)))![1]!.trim();
const LIGHT = surface(":root {");
const DARK = surface(':root[data-theme="dark"] {');
const ground = (page: Page) => page.evaluate(() => getComputedStyle(document.documentElement).backgroundColor);

for (const [stored, scheme, want] of [
  ["dark", "light", DARK],
  ["light", "dark", LIGHT],
  ["system", "dark", DARK],
  ["system", "light", LIGHT],
] as const) {
  test(`the first paint is the ${stored} theme's ground (OS ${scheme}), before the app's own scripts`, async ({ browser }) => {
    const context = await browser.newContext({ colorScheme: scheme });
    const page = await context.newPage();
    await page.addInitScript((t) => localStorage.setItem("whisper.theme", t), stored);
    // Nothing of the app's own runs: only what index.html itself paints.
    await page.route("**/src/main.tsx*", (r) => r.abort());
    await page.goto("/");
    expect(await ground(page)).toBe(want);
    await context.close();
  });
}

test("the UI tells the core it has painted, once, so the window is shown only then", async ({ page }) => {
  await mockTauri(page, {});
  await page.goto("/");
  await expect.poll(async () => (await calls(page, "main_window_ready")).length).toBe(1);
  await page.waitForTimeout(300);
  expect(await calls(page, "main_window_ready")).toHaveLength(1);
});

test("the pinned-HUD window, which loads the same page, doesn't say the main window is ready", async ({ page }) => {
  await mockTauri(page, {}, "hud");
  await page.goto("/");
  await page.waitForTimeout(500);
  expect(await calls(page, "main_window_ready")).toHaveLength(0);
});
