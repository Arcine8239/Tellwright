import { expect, test, type Page } from "@playwright/test";
import { mockTauri, type Responses } from "./support/tauri";
import { AGENT, LIST, job } from "./support/designFixtures";
import { goSection, menuPill, openMenu } from "./support/menu";

// Captures the other design specs don't take: a Declined row beside a Done row, and
// the Dashboard's tabs wrapping. A case FAILS when the thing it is named for isn't on screen. Skipped
// unless DESIGN_CAPTURE=1; DESIGN_OUT picks the folder.
test.skip(!process.env.DESIGN_CAPTURE, "set DESIGN_CAPTURE=1 to capture the design-pass screens");

const OUT = process.env.DESIGN_OUT ?? "test-results/design-operator";

async function open(page: Page, responses: Responses) {
  await mockTauri(page, responses);
  await page.goto("/");
  await expect(menuPill(page)).toBeVisible();
}

const ROWS = [
  job("J8", { text: "Find the bus timetable for Saturday", status: "done", headline: "Route 66 leaves at 8:12." }),
  job("J7", { text: "Email the timetable to Sam", status: "declined", headline: null }),
];
const NAMES = ["Notes", "Everything", "Weekly planning", "Inbox triage", "Release checklist", "Reading list", "Travel", "Groceries", "Averyveryveryveryveryveryveryveryveryveryveryveryveryverylongunbrokenname"];

for (const scheme of ["light", "dark"] as const) {
  for (const [width, height] of [
    [720, 600],
    [1040, 720],
  ]) {
    test.describe(`${scheme}, ${width}`, () => {
      test.use({ viewport: { width, height }, colorScheme: scheme });

      test("Done and Declined rows", async ({ page }) => {
        await open(page, { ...AGENT, agent_jobs_list: { ...LIST, jobs: ROWS }, agent_requests_list: [] });
        await goSection(page, "Agent");
        const done = page.getByTestId("job-row-J8");
        const declined = page.getByTestId("job-row-J7");
        await declined.scrollIntoViewIfNeeded();
        await expect(done.locator('[data-mark="tick"]')).toBeInViewport();
        await expect(declined.locator('[data-mark="line"]')).toBeInViewport();
        await expect(declined).toContainText("Declined");
        await page.screenshot({ path: `${OUT}/op01-done-declined-${width}-${scheme}.png` });
      });

      test("the Dashboard's tabs wrapping", async ({ page }) => {
        const tabs = NAMES.map((name, i) => ({ id: i + 1, name, position: i }));
        await open(page, { agent_state: { state: "idle", badge: 0 }, agent_dashboard_get: { tabs, blocks: [] }, agent_dashboard_apply: null });
        await (await openMenu(page)).getByRole("button", { name: "Dashboard", exact: true }).first().click();
        const all = page.getByTestId("route-dashboard").getByRole("tab");
        await expect(all.filter({ hasText: "Groceries" })).toBeInViewport();
        const tops = new Set<number>();
        for (const tab of await all.all()) tops.add(Math.round((await tab.boundingBox())!.y));
        expect(tops.size, "the tabs are on one line: nothing wraps").toBeGreaterThan(1);
        await page.screenshot({ path: `${OUT}/op02-dashboard-tabs-${width}-${scheme}.png` });
      });
    });
  }
}
