// Scrolled, the menu pill is its tile alone, in a corner no page text runs under.
import { expect, test } from "@playwright/test";
import { mockIpc, openMeetings } from "./support/meetingsMock";
import { menuPill, openMenu } from "./support/menu";
import { richMeetings } from "./support/richMeetings";
import { mockTauri } from "./support/tauri";

test("scrolled, the pill shrinks to its tile and the page starts beside it", async ({ page }) => {
  await page.setViewportSize({ width: 720, height: 600 });
  await mockIpc(page, richMeetings());
  await openMeetings(page);
  const menu = page.locator(".shell-menu");
  await expect(menu).not.toHaveAttribute("data-compact", "true");
  await page.locator(".shell-scroll").evaluate((el) => {
    const tall = document.createElement("div");
    tall.style.height = "1200px";
    el.firstElementChild!.appendChild(tall);
    el.scrollTop = 300;
  });
  await expect(menu).toHaveAttribute("data-compact", "true");
  await expect.poll(async () => (await menu.boundingBox())!.width).toBeLessThanOrEqual(46);
  const tile = (await menu.boundingBox())!;
  const words = (await page.getByTestId("route-meetings").boundingBox())!;
  expect(words.x).toBeGreaterThanOrEqual(tile.x + tile.width);
});

// On General, low in the list, the menu gives its current page the focus as it
// opens. The box is still a pill then: a list scrolled to show that item slides back as the box grows,
// and a press on an item that is sliding lands on nothing.
test("the list stays where it is while the menu opens", async ({ page }) => {
  await mockTauri(page, { get_app_settings: { onboarding_completed: true, selected_model: "", bindings: {} }, take_main_section: "general" });
  await page.goto("/");
  await expect(menuPill(page)).toHaveText(/Settings/);
  const most = await page.evaluate(async () => {
    const menu = document.querySelector<HTMLElement>(".shell-menu")!;
    const list = menu.querySelector<HTMLElement>(".shell-side")!;
    const most = { menu: 0, list: 0 };
    const t0 = performance.now();
    menu.querySelector<HTMLElement>(".shell-menu__pill")!.click();
    await new Promise<void>((done) => {
      const frame = () => {
        most.menu = Math.max(most.menu, menu.scrollTop);
        most.list = Math.max(most.list, list.scrollTop);
        if (performance.now() - t0 < 900) requestAnimationFrame(frame);
        else done();
      };
      requestAnimationFrame(frame);
    });
    return most;
  });
  expect(most).toEqual({ menu: 0, list: 0 });
  await expect((await openMenu(page)).getByRole("button", { name: /^Settings/ })).toBeFocused();
});

// A pick made while the box is still growing is lost: the test tool scrolls the short box's list to
// reach a lower row, and the box grows between its press and release.
test("openMenu gives the list once every row is inside the box", async ({ page }) => {
  await mockTauri(page, { get_app_settings: { onboarding_completed: true, selected_model: "", bindings: {} } });
  await page.goto("/");
  const nav = await openMenu(page);
  const outside = await nav.evaluate((el) => {
    const bottom = el.closest(".shell-menu")!.getBoundingClientRect().bottom;
    return [...el.querySelectorAll(".sidebar-item")].filter((row) => row.getBoundingClientRect().bottom > bottom).length;
  });
  expect(outside).toBe(0);
});
