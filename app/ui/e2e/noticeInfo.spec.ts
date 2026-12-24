import { expect, test, type Page } from "@playwright/test";
import { emit, mockTauri } from "./support/tauri";
import { menuPill } from "./support/menu";

// VB's finding on Dict Backend's NoticeLevel::Info (the quiet "accuracy model couldn't be loaded"
// notice): the chip and the panel treated it as a warning. It is a calm, neutral note instead.

const INFO = { code: "AccuracyModelMissing", level: "info", source: "model", detail: null };
const WARNING = { code: "PostProcessFailed", level: "warning", source: "dictation", detail: null };
const ERROR = { code: "RecordingFailed", level: "error", source: "dictation", detail: "device lost" };

async function openApp(page: Page, scheme: "light" | "dark", notices: unknown[]) {
  await page.setViewportSize({ width: 1040, height: 720 });
  await page.emulateMedia({ colorScheme: scheme });
  await page.goto("about:blank");
  await mockTauri(page, { get_active_notices: notices });
  await page.goto("/");
  await expect(menuPill(page)).toBeVisible();
}

const chip = (page: Page) => page.locator("button[data-notices]");
/** The chip's icon colour: what the level looks like at a glance. */
const chipIcon = (page: Page) => chip(page).locator("svg").evaluate((e) => getComputedStyle(e).color);

for (const scheme of ["light", "dark"] as const) {
  test.describe(`${scheme}`, () => {
    test("an info notice is one calm note in the footer, never counted as a warning", async ({ page }) => {
      await openApp(page, scheme, [INFO]);
      await expect(chip(page)).toHaveText("1 note");
      await expect(chip(page)).not.toContainText("warning");
      const info = await chipIcon(page);
      await openApp(page, scheme, [WARNING]);
      await expect(chip(page)).toHaveText("1 warning");
      expect(info).not.toBe(await chipIcon(page));
    });

    test("an info notice's row in the panel is neutral: its own icon colour, not the warning's", async ({ page }) => {
      await openApp(page, scheme, [INFO, WARNING]);
      await chip(page).click();
      const row = (title: string) => page.locator("[data-notices] > div").filter({ hasText: title });
      const icon = (title: string) => row(title).locator("svg").first().evaluate((e) => getComputedStyle(e).color);
      await expect(row("Accuracy model not loaded")).toBeVisible();
      await expect(row("Accuracy model not loaded")).toContainText("The accuracy model couldn't be loaded, so dictation is using the live words.");
      const info = await icon("Accuracy model not loaded");
      expect(info).not.toBe(await icon("Pasted without post-processing"));
    });

    test("quiet means quiet: a newly raised info notice pops no toast, a warning or an error still does", async ({ page }) => {
      await openApp(page, scheme, []);
      const toast = page.locator("div[data-notices]");
      await emit(page, "notices-changed", { notices: [INFO], raised: INFO });
      // The chip counts it, but nothing pops up.
      await expect(chip(page)).toHaveText("1 note");
      await page.waitForTimeout(400);
      await expect(toast).toHaveCount(0);
      await emit(page, "notices-changed", { notices: [WARNING, INFO], raised: WARNING });
      await expect(toast).toBeVisible();
      await expect(toast).toContainText("Pasted without post-processing");
      await expect(toast).not.toContainText("Accuracy model not loaded");
      await emit(page, "notices-changed", { notices: [ERROR, WARNING, INFO], raised: ERROR });
      await expect(toast).toContainText("Failed to start recording");
    });

    test("notes are added to the count of what needs attention, sentence case, never merged into it", async ({ page }) => {
      await openApp(page, scheme, [ERROR, INFO]);
      await expect(chip(page)).toHaveText("1 error, 1 note");
      await openApp(page, scheme, [ERROR, WARNING, INFO, { ...INFO, source: "file" }]);
      await expect(chip(page)).toHaveText("1 error, 1 warning, 2 notes");
    });
  });
}
