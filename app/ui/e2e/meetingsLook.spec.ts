import { expect, test, type Page } from "@playwright/test";
import { mockIpc, openMeeting, openMeetings, type MockState } from "./support/meetingsMock";
import { minutes, richMeetings } from "./support/richMeetings";

// Look captures with rich data (support/richMeetings.ts). Capture only. Skipped unless DESIGN_CAPTURE=1.
test.skip(!process.env.DESIGN_CAPTURE, "set DESIGN_CAPTURE=1 to capture the screens");

const SIZES = [
  { name: "1040", width: 1040, height: 720 },
  { name: "720", width: 720, height: 600 },
  { name: "1360", width: 1360, height: 860 },
] as const;

async function shot(page: Page, name: string, size: string, scheme: string) {
  await page.waitForTimeout(350);
  await page.screenshot({ animations: "disabled", path: `${process.env.DESIGN_OUT ?? "test-results/design"}/${name}-${size}-${scheme}.png` });
}

for (const size of SIZES) {
  for (const scheme of ["light", "dark"] as const) {
    test(`meetings look ${size.name} ${scheme}`, async ({ page }) => {
      test.setTimeout(120_000);
      await page.setViewportSize({ width: size.width, height: size.height });
      await page.emulateMedia({ colorScheme: scheme });
      await mockIpc(page, richMeetings());
      await openMeetings(page);
      const row = page.getByRole("navigation", { name: "Your meetings" }).getByRole("button", { name: /Launch readiness/ });
      await expect(row).toBeVisible();
      await expect(page.locator(".meetings-now").getByRole("button", { name: "Start meeting notes" })).toBeVisible();
      await shot(page, "r1-list", size.name, scheme);
      await row.click();
      await expect(page.getByRole("heading", { level: 1, name: /Launch readiness/ })).toBeVisible();
      await expect(page.locator(".meeting-lead")).toContainText("The launch moves to March 3rd");
      await expect(page.locator(".meeting-tasks li")).toHaveCount(8);
      await shot(page, "r2-summary", size.name, scheme);
      await page.getByRole("checkbox").first().check();
      await expect(page.locator(".meeting-tasks .w-inktick")).toBeVisible();
      await shot(page, "r2b-ticked", size.name, scheme);
      await page.getByRole("tab", { name: "Transcript" }).click();
      await expect(page.locator(".meeting-line").first()).toContainText("Let's start with the launch date.");
      await shot(page, "r3-transcript", size.name, scheme);
      await page.getByRole("tab", { name: "Your notes" }).click();
      await expect(page.getByRole("tabpanel").getByRole("textbox")).toHaveValue(/retry bug/);
      await shot(page, "r3b-notes", size.name, scheme);

      const live = richMeetings();
      live.meetings.unshift({ id: 200, started_at: new Date(Date.now() - minutes(12)).toISOString(), ended_at: null, platform: "meet", title: "", status: "recording" });
      live.details[200] = { notes: "1. launch date\n2. retry bug: Priya\n3. help page by Monday", flags: [minutes(3), minutes(8)] };
      await page.goto("about:blank");
      await mockIpc(page, live);
      await page.setViewportSize({ width: 460, height: 560 });
      await page.goto("/src/notepad/index.html");
      await expect(page.getByRole("textbox", { name: "Notes" })).toHaveValue(/retry bug/);
      for (const level of [0.02, 0.09, 0.14, 0.06, 0.11, 0.03, 0.1, 0.16, 0.07]) {
        await page.evaluate((l) => (window as any).__emit("meeting-level", l), level);
      }
      await shot(page, "r4-notepad", size.name, scheme);
    });
  }
}

// The states VC asked to see: no meetings, failed, recording, and a long title.
const LONG = "Budget review with the finance team, the regional leads and the hiring panel";
const STATES: { name: string; state: () => MockState; open: boolean; ready: (page: Page) => Promise<void> }[] = [
  {
    name: "r9-live-list",
    open: false,
    state: () => {
      const s = richMeetings();
      s.meetings.unshift({ id: 200, started_at: new Date(Date.now() - minutes(12)).toISOString(), ended_at: null, platform: "meet", title: "Weekly planning", status: "recording" });
      return s;
    },
    ready: async (p) => {
      await expect(p.locator(".meetings-now")).toContainText("Weekly planning");
      await expect(p.locator(".meetings-now").getByRole("button", { name: "Stop" })).toBeVisible();
      await expect(p.getByTestId("meeting-clock")).toContainText(/12:\d\d/);
      for (const level of [0.02, 0.09, 0.14, 0.06, 0.11, 0.03, 0.1, 0.16, 0.07]) await p.evaluate((l) => (window as any).__emit("meeting-level", l), level);
    },
  },
  {
    name: "r5-empty",
    open: false,
    state: () => ({ meetings: [], details: {} }),
    ready: (p) => expect(p.getByTestId("route-meetings").getByRole("heading", { level: 2 })).toBeVisible(),
  },
  {
    name: "r6-failed",
    open: true,
    state: () => {
      const s = richMeetings();
      const first = s.meetings[0]!;
      Object.assign(first, { status: "failed", failure: "The summary model didn't load" });
      s.details[first.id] = { ...s.details[first.id], summary: "" };
      return s;
    },
    ready: (p) => expect(p.getByText("The summary model didn't load")).toBeVisible(),
  },
  {
    name: "r7-recording",
    open: true,
    state: () => {
      const s = richMeetings();
      s.meetings.unshift({ id: 200, started_at: new Date(Date.now() - minutes(12)).toISOString(), ended_at: null, platform: "meet", title: "", status: "recording" });
      s.details[200] = { notes: "launch date", flags: [minutes(3)] };
      return s;
    },
    ready: async (p) => {
      const banner = p.locator(".meetings-now");
      await expect(banner).toContainText("Taking notes");
      await expect(banner.getByTestId("meeting-clock")).toContainText(/12:\d\d/);
      await expect(banner.getByRole("button", { name: "Stop" })).toBeInViewport();
      await expect(p.getByRole("button", { name: "Stop" })).toHaveCount(1);
    },
  },
  {
    name: "r8-long-title",
    open: true,
    state: () => {
      const s = richMeetings();
      s.meetings[0]!.title = LONG;
      return s;
    },
    ready: (p) => expect(p.getByRole("heading", { level: 1, name: LONG })).toBeVisible(),
  },
];

for (const size of SIZES) {
  for (const scheme of ["light", "dark"] as const) {
    for (const { name, state, open, ready } of STATES) {
      test(`meetings look ${name} ${size.name} ${scheme}`, async ({ page }) => {
        await page.setViewportSize({ width: size.width, height: size.height });
        await page.emulateMedia({ colorScheme: scheme });
        await mockIpc(page, state());
        await (open ? openMeeting(page) : openMeetings(page));
        await ready(page);
        await shot(page, name, size.name, scheme);
      });
    }
  }
}
