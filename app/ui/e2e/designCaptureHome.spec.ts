import { expect, test, type Page } from "@playwright/test";
import { menuPill, openMenu } from "./support/menu";
import { mockTauri } from "./support/tauri";

// The top of Home with something to say: the greeting, how many things need the user (ringed), the
// yellow dictation banner with its keys and line, and the waiting chats. The other dashboard captures
// have no keys and no chats, so none of this shows in them. A case FAILS when a part is missing.
// Skipped unless DESIGN_CAPTURE=1; DESIGN_OUT picks the folder.
test.skip(!process.env.DESIGN_CAPTURE, "set DESIGN_CAPTURE=1 to capture the design-pass screens");
test.use({ launchOptions: { args: ["--disable-gpu"] } });

const OUT = process.env.DESIGN_OUT ?? "test-results/design-home";
const SIZES = [
  { name: "1040", width: 1040, height: 720 },
  { name: "720", width: 720, height: 600 },
] as const;

const SETTINGS = {
  onboarding_completed: true,
  selected_model: "",
  debug_mode: false,
  post_process_enabled: false,
  bindings: { transcribe: { id: "transcribe", name: "Dictate", description: "", default_binding: "ctrl+alt+d", current_binding: "ctrl+alt+d" } },
};
const QUICK = {
  running: [{ job: "j1", thread: "t1", title: "Compare three monitors for the desk", step: "Reading prices", waiting: true }],
  recent: [
    { thread: "t2", title: "Email the table to Sam", status: "needs_you", at: "2026-12-24T13:00:00Z" },
    { thread: "t3", title: "Find the February invoice", status: "done", at: "2026-12-24T10:20:00Z" },
  ],
  waiting: 2,
};

/** The ring goes round the number and its stroke ends before the next word starts. */
async function ringClear(page: Page) {
  const got = await page.locator(".home-count").evaluate((count) => {
    const ring = count.querySelector("path")!.getBoundingClientRect();
    const words = (node: Node, from: number) => {
      const range = document.createRange();
      range.setStart(node, from);
      range.setEnd(node, node.textContent!.length);
      return range.getClientRects()[0];
    };
    const number = words(count.firstChild!, 0);
    const next = count.nextSibling!;
    return {
      left: number.left - ring.left,
      right: ring.right - number.right,
      gap: words(next, next.textContent!.search(/\S/)).left - (ring.right + 1.75),
    };
  });
  expect(got.left, "the ring starts inside the number").toBeGreaterThan(0);
  expect(got.right, "the ring ends inside the number").toBeGreaterThan(0);
  expect(got.gap, "the ring crosses into the next word").toBeGreaterThan(0);
}

/* One, two and three digits ("One" is said in words). */
for (const count of [1, 2, 12, 120])
  test(`the ring round ${count} sits round the number only`, async ({ page }) => {
    const recent = Array.from({ length: count }, (_, i) => ({ thread: `t${i}`, title: `Chat ${i}`, status: "needs_you", at: "2026-12-24T13:00:00Z" }));
    await mockTauri(page, {
      get_app_settings: SETTINGS,
      agent_quick_read: { running: [], recent, waiting: count },
      agent_dashboard_get: { tabs: [], blocks: [] },
    });
    await page.goto("/");
    await (await openMenu(page)).getByRole("button", { name: "Dashboard", exact: true }).first().click();
    await expect(page.locator(".home-top .w-lede")).toContainText(count === 1 ? "One thing needs you." : `${count} things need you.`);
    await page.waitForTimeout(1500);
    await ringClear(page);
  });

for (const size of SIZES)
  for (const scheme of ["light", "dark"] as const)
    test(`home top ${size.name} ${scheme}`, async ({ page }) => {
      await page.setViewportSize({ width: size.width, height: size.height });
      await page.emulateMedia({ colorScheme: scheme });
      await mockTauri(page, {
        get_app_settings: SETTINGS,
        agent_quick_read: QUICK,
        agent_state: { state: "waiting", badge: 2, detail: null },
        agent_dashboard_get: { tabs: [{ id: 1, name: "Notes", position: 0 }], blocks: [] },
      });
      await page.goto("/");
      await expect(menuPill(page)).toBeVisible();
      await (await openMenu(page)).getByRole("button", { name: "Dashboard", exact: true }).first().click();
      const top = page.locator(".home-top");
      await expect(top.locator(".w-lede")).toContainText("2 things need you.");
      await expect(top.locator(".home-count")).toBeVisible();
      await expect(top.getByText("Press the keys. Say it.")).toBeInViewport({ ratio: 1 });
      await expect(top.getByText("Email the table to Sam")).toBeVisible();
      // The swash and the ring draw themselves in first.
      await page.waitForTimeout(1500);
      await ringClear(page);
      await page.screenshot({ path: `${OUT}/op-home-${size.name}-${scheme}.png`, fullPage: true });
    });
