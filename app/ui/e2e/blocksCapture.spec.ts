import { expect, test, type Page } from "@playwright/test";
import { openFilledDashboard, showWholePage } from "./support/blocksPage";

// Pictures of every dashboard block, pinned window and chart, from the dev-only gallery page (invented data, no
// backend): light and dark, at 1040 and 720, with less motion so each is at its end; then frame strips of the
// movements. It checks that the page drew without an error, nothing more. Skipped unless DESIGN_CAPTURE=1.
// DESIGN_OUT picks the folder; the pictures land in its "blocks" folder.
test.skip(!process.env.DESIGN_CAPTURE, "set DESIGN_CAPTURE=1 to capture the blocks");

const out = `${process.env.DESIGN_OUT ?? "test-results/design"}/blocks`;
const VIEWS = {
  home: "view=home",
  states: "view=states",
  stress: "view=stress",
  tables: "view=stress&only=table,notes_table",
  "tables-rtl": "view=stress&only=table,notes_table&dir=rtl",
  "tables-mixed": "view=mixed",
  "tables-mixed-rtl": "view=mixed&dir=rtl",
  dates: "view=dates",
  pinned: "view=pinned",
  text: "view=blocks&only=text,layout",
  lists: "view=blocks&only=lists,tables",
  time: "view=blocks&only=time",
  data: "view=blocks&only=data,status",
  media: "view=blocks&only=media,info",
  inputs: "view=blocks&only=inputs",
};

async function gallery(page: Page, query: string, scheme: string) {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.goto(`/src/blocks/gallery/index.html?theme=${scheme}&${query}`);
  await expect(page.locator(".wb").first()).toBeVisible();
  await page.evaluate(() => document.fonts.ready);
  return errors;
}

for (const [name, query] of Object.entries(VIEWS))
  for (const width of [1040, 720])
    for (const scheme of ["light", "dark"] as const)
      test(`blocks ${name} ${width} ${scheme}`, async ({ page }) => {
        await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
        await page.setViewportSize({ width, height: 900 });
        const errors = await gallery(page, query, scheme);
        await page.waitForTimeout(400);
        await page.screenshot({ path: `${out}/${name}-${width}-${scheme}.png`, fullPage: true });
        expect(errors).toEqual([]);
      });

for (const width of [1040, 720])
  for (const scheme of ["light", "dark"] as const)
    test(`the real Dashboard page ${width} ${scheme}`, async ({ page }) => {
      await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
      await page.setViewportSize({ width, height: 720 });
      for (const [name, tab] of [["page", "Home"], ["page-hard", "Hard cases"]] as const) {
        await page.setViewportSize({ width, height: 720 });
        await openFilledDashboard(page, tab);
        await showWholePage(page);
        await page.waitForTimeout(400);
        await page.screenshot({ path: `${out}/${name}-${width}-${scheme}.png` });
      }
    });

test("blocks home 1040 in high contrast", async ({ page }) => {
  await page.emulateMedia({ forcedColors: "active", reducedMotion: "reduce" });
  await page.setViewportSize({ width: 1040, height: 900 });
  await gallery(page, "view=home", "light");
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${out}/home-1040-forced.png`, fullPage: true });
});

/** Six moments of one movement: do it, hold every animation, then set each one's own clock. */
const STRIPS: [name: string, type: string, target: string, typed?: string][] = [
  ["tick", "checklist", "li:not(.is-done) label"],
  ["row", "checklist", ".wb-addrow input", "Buy stamps"],
  ["roll", "counter", ".wb-controls button:last-child"],
  ["toggle", "toggles", ".wb-switch"],
  ["tab", "tabs", "[role=tab]:last-child"],
  ["star", "rating", ".wb-stars button:last-child"],
];
for (const [name, type, target, typed] of STRIPS)
  test(`blocks motion ${name}`, async ({ page }) => {
    await page.emulateMedia({ reducedMotion: "no-preference" });
    await page.setViewportSize({ width: 1180, height: 900 });
    await gallery(page, "view=motion", "light");
    const card = page.locator(`.g-cell[data-type="${type}"] .wb`).first();
    await page.waitForTimeout(1500);
    await card.scrollIntoViewIfNeeded();
    if (typed) {
      await card.locator(target).fill(typed);
      await page.keyboard.press("Enter");
    } else await card.locator(target).first().click();
    await page.evaluate(() => document.getAnimations().forEach((a) => a.pause()));
    for (const [i, t] of [0, 60, 130, 220, 360, 700].entries()) {
      await page.evaluate((at) => document.getAnimations().forEach((a) => (a.currentTime = at)), t);
      await card.screenshot({ path: `${out}/motion-${name}-${i}.png`, animations: "allow" });
    }
  });
