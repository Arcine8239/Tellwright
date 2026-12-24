import { expect, test, type Page } from "@playwright/test";
import { baseState, mockIpc, openMeetings, type MockState } from "./support/meetingsMock";
import { mockTauri } from "./support/tauri";
import { RICH_BLOCKS, RICH_TABS, RICH_TODAY, RICH_WORDS, type Row } from "./support/richSample";
import { richMeetings } from "./support/richMeetings";
import { goSection } from "./support/menu";

// Design-pass captures (the CoS's "perfect app" pass): every Meetings and Words state, light and
// dark, at 1040×720 and 720×600, into test-results/design/. Capture only: it asserts that each state
// rendered, nothing more. Skipped unless DESIGN_CAPTURE=1, so it never joins the normal suite.
test.skip(!process.env.DESIGN_CAPTURE, "set DESIGN_CAPTURE=1 to capture the design-pass screens");

const SIZES = [
  { name: "1040", width: 1040, height: 720 },
  { name: "720", width: 720, height: 600 },
] as const;
const SCHEMES = ["light", "dark"] as const;

/** Lets transitions settle (the tab glide, the pill fade) before the shot. */
async function shot(page: Page, name: string, size: string, scheme: string) {
  await page.waitForTimeout(350);
  // DESIGN_OUT keeps them out of test-results, which the next Playwright run clears.
  const out = process.env.DESIGN_OUT ?? "test-results/design";
  await page.screenshot({ animations: "disabled", path: `${out}/${name}-${size}-${scheme}.png`, fullPage: true });
}

type Meeting = { id: number; started_at: string; ended_at: string | null; platform: string | null; title: string; status: string };
const withStatus = (status: string, mutate?: (s: MockState) => void) => {
  const s = baseState();
  (s.meetings.find((m) => m.id === 3) as Meeting).status = status;
  if (status !== "ready") s.details[3].summary = "";
  mutate?.(s);
  return s;
};


const MEETING_STATES: { name: string; state: () => MockState; then?: (page: Page) => Promise<void> }[] = [
  { name: "m00-rich", state: richMeetings },
  { name: "m01-summary", state: baseState },
  { name: "m02-transcript", state: baseState, then: (p) => p.getByRole("tab", { name: "Transcript" }).click() },
  { name: "m03-notes", state: baseState, then: (p) => p.getByRole("tab", { name: "Your notes" }).click() },
  { name: "m04-settings", state: baseState, then: (p) => p.getByTestId("page").getByRole("button", { name: "Settings" }).click() },
  { name: "m05-empty", state: () => ({ meetings: [], details: {} }) },
  { name: "m06-failed", state: () => withStatus("failed") },
  { name: "m07-waiting", state: () => withStatus("waiting") },
  { name: "m08-processing", state: () => withStatus("processing") },
  {
    name: "m09-interrupted",
    state: () =>
      withStatus("ready", (s) =>
        s.meetings.push({ id: 4, started_at: "2026-11-29T11:00:00Z", ended_at: null, platform: "meet", title: "Cut off", status: "unfinished" }),
      ),
  },
  {
    name: "m10-long-titles",
    state: () =>
      withStatus("ready", (s) => {
        (s.meetings.find((m) => m.id === 3) as Meeting).title =
          "Quarterly budget review with the regional finance leads and the platform team about hiring";
      }),
  },
  {
    name: "m11-recording",
    state: baseState,
    then: async (p) => {
      await p.getByRole("button", { name: "Start meeting notes" }).click();
      await expect(p.getByRole("navigation", { name: "Your meetings" })).toContainText("Recording");
    },
  },
];

for (const size of SIZES) {
  for (const scheme of SCHEMES) {
    test(`meetings ${size.name} ${scheme}`, async ({ page }) => {
      test.setTimeout(120_000);
      await page.setViewportSize({ width: size.width, height: size.height });
      await page.emulateMedia({ colorScheme: scheme });
      for (const m of MEETING_STATES) {
        await page.goto("about:blank");
        await mockIpc(page, m.state());
        await openMeetings(page);
        // The list is its own page: open the newest, except where there is none or the list itself is the point
        // (Settings and Start sit on it).
        if (m.name === "m00-rich") await shot(page, "m00-list", size.name, scheme);
        if (!["m04-settings", "m05-empty", "m11-recording"].includes(m.name)) {
          await page.getByRole("navigation", { name: "Your meetings" }).getByRole("button").first().click();
        }
        await m.then?.(page);
        await shot(page, m.name, size.name, scheme);
      }
      // The meeting that fails to open.
      await page.goto("about:blank");
      await mockIpc(page, baseState());
      await page.addInitScript(() => {
        const w = window as unknown as Record<string, any>;
        const invoke = w.__TAURI_INTERNALS__.invoke;
        w.__TAURI_INTERNALS__.invoke = async (cmd: string, args: unknown) => {
          if (cmd === "meeting_get") throw "no such row";
          return invoke(cmd, args);
        };
      });
      await openMeetings(page);
      await page.getByRole("navigation", { name: "Your meetings" }).getByRole("button").first().click();
      await expect(page.getByText("Couldn't open this meeting. Try again.")).toBeVisible();
      await shot(page, "m12-open-error", size.name, scheme);
      // The notepad beside a live call.
      await page.goto("about:blank");
      const live = baseState();
      live.meetings.push({ id: 9, started_at: new Date(Date.now() - 65_000).toISOString(), ended_at: null, platform: "meet", title: "", status: "recording" });
      live.details[9] = { notes: "1. budget\n2. hiring", flags: [] };
      await mockIpc(page, live);
      await page.goto("/src/notepad/index.html");
      await expect(page.getByRole("textbox", { name: "Notes" })).toHaveValue("1. budget\n2. hiring");
      await shot(page, "m13-notepad", size.name, scheme);
    });
  }
}


async function openWords(page: Page, responses: Record<string, unknown>) {
  await mockTauri(page, { words_learning_get: { from_drafts: true, after_paste: null }, ...responses });
  await page.goto("/");
  await goSection(page, "Dictation");
  await page.getByRole("button", { name: "Your words" }).click();
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Your words");
}

for (const size of SIZES) {
  for (const scheme of SCHEMES) {
    test(`words ${size.name} ${scheme}`, async ({ page }) => {
      test.setTimeout(120_000);
      await page.setViewportSize({ width: size.width, height: size.height });
      await page.emulateMedia({ colorScheme: scheme });
      await openWords(page, { words_list: RICH_WORDS });
      await shot(page, "w01-in-use", size.name, scheme);
      await page.getByRole("radio", { name: "To review" }).click();
      await shot(page, "w02-review", size.name, scheme);
      await page.getByRole("radio", { name: "Never learn" }).click();
      await shot(page, "w03-never", size.name, scheme);
      await page.getByRole("radio", { name: "In use" }).click();
      await page.getByRole("button", { name: "Edit Tauri" }).click();
      await shot(page, "w04-editing", size.name, scheme);
      await page.getByRole("searchbox", { name: "Find a word" }).fill("zzz");
      await shot(page, "w05-no-match", size.name, scheme);
      await page.getByRole("textbox", { name: "Spelling", exact: true }).last().fill("one two three four five");
      await page.getByRole("button", { name: "Add", exact: true }).click();
      await shot(page, "w06-invalid", size.name, scheme);

      await page.goto("about:blank");
      await openWords(page, { words_list: [] });
      await shot(page, "w07-empty", size.name, scheme);
      await page.goto("about:blank");
      await openWords(page, { words_list: { __error: "database is locked" } });
      await shot(page, "w08-load-error", size.name, scheme);
    });
  }
}

// The Dashboard (the design pass's third screen): a tab of the user's blocks, every block type from
// the catalogue, the first-run empty state, a failed read, and the pinned HUD window.
async function openDashboard(page: Page, blocks: Row[], responses: Record<string, unknown> = {}, label = "main") {
  await mockTauri(page, { agent_state: { state: "idle", badge: 0 }, agent_dashboard_apply: null, ...responses }, label);
  await page.addInitScript(
    ({ tabs, blocks }) => {
      const w = window as unknown as Record<string, any>;
      const invoke = w.__TAURI_INTERNALS__.invoke;
      w.__TAURI_INTERNALS__.invoke = async (cmd: string, args: any = {}) => {
        if (cmd === "agent_dashboard_get" && !("agent_dashboard_get" in w.__mock.responses)) {
          return { tabs, blocks: args.tab == null ? [] : blocks.filter((b: any) => b.tab === args.tab) };
        }
        return invoke(cmd, args);
      };
    },
    { tabs: RICH_TABS, blocks },
  );
  await page.goto("/");
}

for (const size of SIZES) {
  for (const scheme of SCHEMES) {
    test(`dashboard ${size.name} ${scheme}`, async ({ page }) => {
      test.setTimeout(120_000);
      await page.setViewportSize({ width: size.width, height: size.height });
      await page.emulateMedia({ colorScheme: scheme });
      await openDashboard(page, RICH_BLOCKS);
      await goSection(page, "Dashboard");
      await expect(page.getByTestId("route-dashboard")).toBeVisible();
      await expect(page.locator('[data-block-id="10"]')).toBeVisible();
      await shot(page, "d01-today", size.name, scheme);
      await page.getByRole("tab", { name: "Every block" }).click();
      await expect(page.locator('[data-block-id="100"]')).toBeAttached();
      await shot(page, "d02-every-block", size.name, scheme);

      await page.goto("about:blank");
      await mockTauri(page, { agent_state: { state: "idle", badge: 0 }, agent_dashboard_get: { tabs: [], blocks: [] } });
      await page.goto("/");
      await goSection(page, "Dashboard");
      await expect(page.getByText("Your dashboard is empty")).toBeVisible();
      await shot(page, "d03-empty", size.name, scheme);

      await page.goto("about:blank");
      await mockTauri(page, { agent_state: { state: "idle", badge: 0 }, agent_dashboard_get: { __error: "storage: database is locked" } });
      await page.goto("/");
      await goSection(page, "Dashboard");
      await expect(page.getByRole("alert")).toBeVisible();
      await shot(page, "d04-load-error", size.name, scheme);

      await page.goto("about:blank");
      await openDashboard(page, RICH_TODAY, {}, "hud");
      await expect(page.getByTestId("hud")).toBeVisible();
      await shot(page, "d05-hud", size.name, scheme);
    });
  }
}
