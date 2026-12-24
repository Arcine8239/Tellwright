import { expect, test, type Page } from "@playwright/test";
import { mockTauri } from "./support/tauri";
import { DICTATION } from "./support/designFixtures";
import { menuPill, openMenu } from "./support/menu";

// d254: before and after captures of the Words page header (the after-typing switch), light and dark,
// off and on. Capture only: it asserts that the page rendered, nothing more. Skipped unless
// AP_CAPTURE=1, so it never joins the normal suite. AP_OUT picks the folder (before/ or after/).
test.skip(!process.env.AP_CAPTURE, "set AP_CAPTURE=1 to capture the Words header");

const word = (id: number, text: string, heard: string[], over: Record<string, unknown> = {}) => ({
  id,
  text,
  heard,
  pending: [],
  off: [],
  kind: "replacement",
  source: "manual",
  state: "active",
  pinned: false,
  hits: 0,
  created: "2026-11-30T10:00:00Z",
  last_used: null,
  ...over,
});
const WORDS = [
  word(1, "Oriven", ["Orivan"], { source: "draft", hits: 4, last_used: "2026-11-29T09:00:00Z" }),
  word(2, "Tauri", ["Tori"], { pinned: true }),
  word(3, "Gemma", ["Jemma"], { state: "suggested", source: "draft" }),
];

async function open(page: Page, afterPaste: boolean | null, readerBuilt = true) {
  await page.goto("about:blank");
  await mockTauri(page, {
    ...DICTATION,
    words_list: WORDS,
    words_learning_get: { from_drafts: true, after_paste: afterPaste },
    // d261: the switch shows only when the core says the after-paste reader is built.
    words_after_paste_reader: readerBuilt,
  });
  await page.goto("/");
  await expect(menuPill(page)).toBeVisible();
  await (await openMenu(page)).getByRole("button", { name: /^Dictation/ }).first().click();
  await page
    .getByRole("navigation", { name: "Dictation settings" })
    .getByRole("button", { name: /words/i })
    .first()
    .click();
  await expect(page.locator(".ds-head h1")).toBeVisible();
  await page.waitForTimeout(500);
}

for (const scheme of ["light", "dark"] as const) {
  for (const [state, value] of [["off", null], ["on", true]] as const) {
    test(`words header ${scheme} ${state}`, async ({ page }) => {
      await page.setViewportSize({ width: 880, height: 560 });
      await page.emulateMedia({ colorScheme: scheme });
      await open(page, value);
      const out = process.env.AP_OUT ?? "test-results/ap";
      await page.screenshot({ path: `${out}/words-${scheme}-${state}.png` });
    });
  }
  test(`words header ${scheme} reader not built`, async ({ page }) => {
    await page.setViewportSize({ width: 880, height: 560 });
    await page.emulateMedia({ colorScheme: scheme });
    await open(page, null, false);
    const out = process.env.AP_OUT ?? "test-results/ap";
    await page.screenshot({ path: `${out}/words-${scheme}-reader-not-built.png` });
  });
  test(`words header ${scheme} narrow`, async ({ page }) => {
    await page.setViewportSize({ width: 720, height: 560 });
    await page.emulateMedia({ colorScheme: scheme });
    await open(page, null);
    const out = process.env.AP_OUT ?? "test-results/ap";
    await page.screenshot({ path: `${out}/words-${scheme}-narrow.png` });
  });
}
