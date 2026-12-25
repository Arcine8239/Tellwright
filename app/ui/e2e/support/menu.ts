// The sections menu is closed until asked for: a glass pill that grows into the list.
import { expect, type Locator, type Page } from "@playwright/test";

/** The pill: what shows once the app is up. */
export const menuPill = (page: Page): Locator => page.locator(".shell-menu__pill");

/** Open the menu if it is closed, and give the list in it. It folds a moment after a pick, so pick a
 * section with goSection, which waits: opening again before then finds a menu about to close. */
export async function openMenu(page: Page): Promise<Locator> {
  const pill = menuPill(page);
  if ((await pill.getAttribute("aria-expanded")) !== "true") await pill.click();
  // Not before the box has grown: a row still outside it gets scrolled to by the click itself, and
  // the box growing between press and release then moves the row from under the release.
  await page.locator(".shell-menu").evaluate((e) => Promise.allSettled(e.getAnimations().map((a) => a.finished)));
  return page.getByRole("navigation", { name: "Sections" });
}

/** Pick a section from the menu (the menu is closed at every width until opened). */
export async function goSection(page: Page, name: string) {
  // A count adds words after the name.
  await (await openMenu(page)).getByRole("button", { name: new RegExp(`^${name}($|,)`) }).click();
  await expect(menuPill(page)).toHaveAttribute("aria-expanded", "false");
  await pageSettled(page);
}

/** The page stands back while the menu is open and springs forward after: wait, or a measure lands
 * mid-spring. */
export async function pageSettled(page: Page) {
  await page.locator(".shell-panel").evaluate((e) => Promise.allSettled(e.getAnimations().map((a) => a.finished)));
}

/** Open one of Settings' own pages: General, AI models, Debug or About. */
export async function goSettingsPage(page: Page, name: string) {
  await goSection(page, "Settings");
  // A row's name goes on with what the page holds.
  await page.getByRole("navigation", { name: "Settings" }).getByRole("button", { name: new RegExp(`^${name}`) }).click();
  await expect(page.getByRole("button", { name: "Back to Settings" })).toBeVisible();
}
