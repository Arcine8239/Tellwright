// The menu open over Home and over a list, and a six-frame strip of each motion: the menu opening,
// the title underline, the tick and the press blot. A state that is not on screen FAILS (no picture).
// Skipped unless DESIGN_CAPTURE=1; DESIGN_OUT picks the folder.
import { expect, test, type Locator, type Page } from "@playwright/test";
import { menuPill, openMenu } from "./support/menu";
import { baseState, mockIpc, openMeeting, openMeetings } from "./support/meetingsMock";
import { richMeetings } from "./support/richMeetings";
import { RICH_TABS, RICH_TODAY } from "./support/richSample";
import { mockTauri } from "./support/tauri";

test.skip(!process.env.DESIGN_CAPTURE, "set DESIGN_CAPTURE=1 to capture the design-pass screens");

const OUT = process.env.DESIGN_OUT ?? "test-results/design-look";
const SCHEMES = ["light", "dark"] as const;
const FRAMES = 6;

// Home, filled: the meetings mock has no dashboard, so Home stayed on its loading boxes under the menu.
const HOME = {
  agent_state: { state: "idle", badge: 0 },
  agent_dashboard_get: { tabs: RICH_TABS, blocks: RICH_TODAY },
  agent_quick_read: {
    running: [],
    recent: [{ thread: "t2", title: "Email the table to Sam", status: "needs_you", at: "2026-12-24T13:00:00Z" }],
    waiting: 1,
  },
  "plugin:app|version": "0.4.0",
};

/** The menu folds a moment after a pick: until then it is still over the page, and counts as open. */
async function settled(page: Page) {
  await expect(menuPill(page)).toHaveAttribute("aria-expanded", "false");
  await page.waitForTimeout(900);
}

/** The menu is open now, with its sections in it: otherwise there is no picture. */
async function shootOpen(page: Page, path: string) {
  await expect(menuPill(page)).toHaveAttribute("aria-expanded", "true");
  await expect(page.getByRole("navigation", { name: "Sections" }).getByRole("button").first()).toBeVisible();
  await page.screenshot({ path });
}

/** Pauses every animation inside `scope` and gives how many there are. */
const hold = (page: Page, scope: string) =>
  page.evaluate((selector) => {
    const found = document.getAnimations().filter((a) => {
      const target = (a.effect as KeyframeEffect | null)?.target;
      return !!target?.closest(selector);
    });
    for (const a of found) a.pause();
    (window as unknown as { __held: Animation[] }).__held = found;
    return found.length;
  }, scope);

/** Six pictures of `region` from the held animations' start to `upTo` of their end. */
async function strip(page: Page, name: string, region: Locator | { x: number; y: number; width: number; height: number }, upTo = 1) {
  const box = "boundingBox" in region ? await region.boundingBox() : region;
  expect(box, `${name}: its region is not on screen`).not.toBeNull();
  const clip = { x: Math.max(0, box!.x - 16), y: Math.max(0, box!.y - 16), width: box!.width + 32, height: box!.height + 32 };
  for (let i = 0; i < FRAMES; i++) {
    await page.evaluate((f) => {
      const held = (window as unknown as { __held: Animation[] }).__held;
      const ends = held.map((a) => Number(a.effect!.getComputedTiming().endTime));
      const longest = Math.max(...ends);
      held.forEach((a, n) => (a.currentTime = Math.min(longest * f, ends[n]!)));
    }, (i / (FRAMES - 1)) * upTo);
    await page.screenshot({ path: `${OUT}/${name}-frame${i + 1}.png`, clip });
  }
}

for (const scheme of SCHEMES) {
  test.describe(`look ${scheme}`, () => {
    test.beforeEach(async ({ page }) => {
      await page.setViewportSize({ width: 1040, height: 720 });
      await page.emulateMedia({ colorScheme: scheme, reducedMotion: "no-preference" });
      await mockIpc(page, richMeetings());
    });

    test("menu open over Home, and the menu opening", async ({ page }) => {
      await mockTauri(page, HOME);
      await page.goto("/");
      await expect(menuPill(page)).toBeVisible();
      await (await openMenu(page)).getByRole("button", { name: /^(Home|Dashboard)/ }).first().click();
      await expect(page.locator(".w-title").first()).toBeVisible();
      // The filled page, not its loading boxes.
      const home = page.getByTestId("route-dashboard");
      await expect(home.locator(".dash-cell[data-block-id]").first()).toBeVisible();
      await expect(home.locator(".dash-skeleton")).toHaveCount(0);
      await settled(page);

      // Opened and held in one go, so the first frame is the start.
      const held = await page.evaluate(() => {
        document.querySelector<HTMLElement>(".shell-menu__pill")!.click();
        return new Promise<number>((done) =>
          requestAnimationFrame(() => {
            const found = document.getAnimations().filter((a) => (a.effect as KeyframeEffect | null)?.target?.closest(".shell-menu"));
            for (const a of found) a.pause();
            (window as unknown as { __held: Animation[] }).__held = found;
            done(found.length);
          }),
        );
      });
      expect(held, "the menu opened with no motion").toBeGreaterThan(0);
      const menu = page.getByRole("navigation", { name: "Sections" });
      // Held at the start it is still the pill: the room it grows into is fixed, and it is looked
      // for at the end.
      await strip(page, `menu-opening-${scheme}`, { x: 16, y: 16, width: 310, height: 500 });
      await expect(menu).toBeVisible();
      await expect(menu.getByRole("button").first()).toBeVisible();
      await shootOpen(page, `${OUT}/menu-over-home-${scheme}.png`);
    });

    test("menu open over a list", async ({ page }) => {
      await openMeetings(page);
      await expect(page.getByRole("navigation", { name: "Your meetings" }).getByRole("button").first()).toBeVisible();
      await settled(page);
      await openMenu(page);
      await page.waitForTimeout(900);
      await shootOpen(page, `${OUT}/menu-over-list-${scheme}.png`);
    });

    test("the title underline being drawn", async ({ page }) => {
      await openMeetings(page);
      await settled(page);
      const title = page.locator(".w-pen-title").first();
      await expect(title.locator(".w-swash")).toBeVisible();
      expect(await hold(page, ".w-swash"), "no underline motion").toBeGreaterThan(0);
      await strip(page, `swash-${scheme}`, title);
    });

    test("a task being ticked", async ({ page }) => {
      await mockIpc(page, baseState());
      await openMeeting(page);
      await settled(page);
      const box = page.locator(".meeting-tasks__box").first();
      await expect(box).toBeVisible();
      await box.getByRole("checkbox").check();
      await expect(box.locator(".w-inktick")).toBeVisible();
      expect(await hold(page, ".w-inktick"), "no tick motion").toBeGreaterThan(0);
      await strip(page, `inktick-${scheme}`, box);
    });

    test("a press leaving its blot", async ({ page }) => {
      await openMeetings(page);
      await settled(page);
      const button = page.locator(".w-btn--primary").first();
      await expect(button).toBeVisible();
      await page.evaluate(() =>
        new MutationObserver(() => {
          const held = document.getAnimations().filter((a) => (a.effect as KeyframeEffect | null)?.target?.matches(".w-blot"));
          for (const a of held) a.pause();
          if (held.length) (window as unknown as { __held: Animation[] }).__held = held;
        }).observe(document.body, { childList: true, subtree: true }),
      );
      await button.hover();
      await page.mouse.down();
      await expect(button.locator(".w-blot")).toHaveCount(1);
      // Short of the end: at the end the blot takes itself away.
      await strip(page, `blot-${scheme}`, button, 0.85);
      await expect(button.locator(".w-blot")).toHaveCount(1);
    });
  });
}
