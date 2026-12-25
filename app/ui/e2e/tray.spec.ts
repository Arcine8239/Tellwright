import { expect, test, type Page } from "@playwright/test";
import { calls, emit, mockTauri } from "./support/tauri";
import { menuPill } from "./support/menu";

// t6 tray-followups (Dict Backend 42c41b2, CoS ruling): a tray item asks the main window for a page.
// A cold start reads the ask with take_main_section; a running window hears the main-section event.
// "dictation/models" opens Dictation › Models (where work mode is); an unknown key changes nothing.

// The list is read even while the menu is closed, so by its element, not its role.
const sidebar = (page: Page) => page.locator('nav[aria-label="Sections"]');
const current = (page: Page) => sidebar(page).locator('[aria-current="page"]');
const dictationPage = (page: Page) => page.getByTestId("route-dictation").getByRole("heading", { level: 1 });

async function start(page: Page, asked: string | null) {
  await mockTauri(page, { take_main_section: asked });
  await page.goto("/");
  await expect(menuPill(page)).toBeVisible();
}

test.describe("t6 tray-followups: the tray picks the main window's page", () => {
  test("a cold start opens Dictation › Models when the tray asked for it", async ({ page }) => {
    await start(page, "dictation/models");
    await expect(current(page)).toHaveText("Dictation");
    await expect(dictationPage(page)).toHaveText("Models and work mode");
  });

  // vb-clapp-L1 (a): take_main_section consumes the ask, as the core's take does, so a reload (the
  // window built again) finds nothing and opens the usual first page (t6-vf-205).
  test("the tray's ask is taken once: a reload opens the usual first page", async ({ page }) => {
    await start(page, "dictation/models");
    await expect(current(page)).toHaveText("Dictation");
    await page.reload();
    await expect(menuPill(page)).toBeVisible();
    await expect.poll(async () => (await calls(page, "take_main_section")).length).toBeGreaterThan(0);
    // The take has answered; give a stale answer time to switch the page before checking it didn't.
    await page.waitForTimeout(500);
    await expect(page.getByRole("heading", { level: 1 })).toHaveText("Dictation");
  });

  test("an unknown key on start leaves the usual first page", async ({ page }) => {
    await start(page, "somewhere/else");
    await expect(page.getByRole("heading", { level: 1 })).toHaveText("Dictation");
  });

  test("a running window follows each event: dashboard, general, dictation/models; unknown keys change nothing", async ({
    page,
  }) => {
    await start(page, null);
    await expect(page.getByRole("heading", { level: 1 })).toHaveText("Dictation");

    await emit(page, "main-section", { section: "dashboard" });
    await expect(current(page)).toHaveText("Dashboard");

    await emit(page, "main-section", { section: "bogus" });
    await expect(current(page)).toHaveText("Dashboard");

    await emit(page, "main-section", { section: "general" });
    await expect(page.getByRole("heading", { level: 1 })).toHaveText("General");

    await emit(page, "main-section", { section: "dictation/models" });
    await expect(current(page)).toHaveText("Dictation");
    await expect(dictationPage(page)).toHaveText("Models and work mode");

    // The user moves on; the next tray ask brings Models back.
    await page.getByRole("button", { name: "Back", exact: true }).click();
    await page.getByRole("navigation", { name: "Dictation settings" }).getByRole("button", { name: /^Keybinds/ }).click();
    await expect(dictationPage(page)).toHaveText("Keybinds");
    await emit(page, "main-section", { section: "dictation/models" });
    await expect(dictationPage(page)).toHaveText("Models and work mode");
  });
});
