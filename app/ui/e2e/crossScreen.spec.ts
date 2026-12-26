import { expect, test, type Locator, type Page } from "@playwright/test";
import { mockTauri, type Responses } from "./support/tauri";
import { AGENT } from "./support/designFixtures";
import { baseState, mockIpc, openMeetings } from "./support/meetingsMock";
import { goSection, goSettingsPage, menuPill } from "./support/menu";

// The cross-screen consistency pass (Dict FE, the CoS's P1 final pass): each finding that is behaviour
// or layout, as a test. Notes: side-session-notes/dict-fe-cross-screen-findings.md (letters A-D are
// the CoS's order; numbers are the findings' own). Specs for other seats: dict-fe-ui-specs.md.

async function openApp(page: Page, responses: Responses) {
  await mockTauri(page, responses);
  await page.goto("/");
  await expect(menuPill(page)).toBeVisible();
}
const box = async (l: Locator) => (await l.boundingBox())!;
const style = (l: Locator, ...props: string[]) =>
  l.evaluate((e, ps) => {
    const s = getComputedStyle(e);
    return ps.map((p) => s.getPropertyValue(p));
  }, props);

/** Contrast between a text colour and a background colour as rendered, by painting each to a canvas. */
async function contrast(page: Page, el: Locator) {
  const [a, b] = await el.evaluate((e) => [getComputedStyle(e).color, getComputedStyle(e).backgroundColor]);
  return page.evaluate(
    ([x, y]) => {
      const rgb = (css: string) => {
        const c = document.createElement("canvas").getContext("2d")!;
        c.fillStyle = css;
        c.fillRect(0, 0, 1, 1);
        return Array.from(c.getImageData(0, 0, 1, 1).data.slice(0, 3));
      };
      const lum = ([r, g, bl]: number[]) => {
        const f = (v: number) => ((v /= 255) <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
        return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(bl);
      };
      const [l1, l2] = [lum(rgb(x)), lum(rgb(y))].sort((p, q) => q - p);
      return (l1 + 0.05) / (l2 + 0.05);
    },
    [a, b],
  );
}

const SHORTCUTS: Responses = {
  ...AGENT,
  agent_shortcuts_list: [{ name: "expenses", steps: "Open the expenses page and sign in" }],
  agent_shortcut_delete: null,
};

test.describe("cross-screen A", () => {
  test.use({ viewport: { width: 720, height: 600 } });

  for (const scheme of ["light", "dark"] as const) {
    test(`A1 (11): a red button's words read at 4.5:1 or better on its red (${scheme})`, async ({ page }) => {
      await page.emulateMedia({ colorScheme: scheme });
      await openApp(page, SHORTCUTS);
      await goSection(page, "Agent");
      await page.getByRole("tab", { name: "Shortcuts" }).click();
      await page.getByRole("button", { name: "Delete expenses" }).click();
      const del = page.getByRole("button", { name: "Delete", exact: true });
      await expect(del).toBeVisible();
      expect(await contrast(page, del)).toBeGreaterThanOrEqual(4.5);
    });
  }

  test("A3 (1): the Agent page's title is set like every other page title", async ({ page }) => {
    await openApp(page, AGENT);
    await goSettingsPage(page, "General");
    const props = ["font-family", "font-size", "font-weight", "letter-spacing"];
    const settings = await style(page.getByRole("heading", { level: 1, name: "General" }), ...props);
    await goSection(page, "Agent");
    const agent = await style(page.getByTestId("route-agent").getByRole("heading", { level: 1 }).first(), ...props);
    expect(agent).toEqual(settings);
  });

  test("A4 (6): the Agent tabs wrap when their row is too narrow, never clipped or scrolled", async ({ page }) => {
    await openApp(page, AGENT);
    await goSection(page, "Agent");
    const tabs = page.getByRole("tab");
    await expect(tabs).toHaveCount(5);
    // As a longer translation or larger text would: the row narrower than the tabs side by side.
    const row = tabs.first().locator("xpath=..");
    await row.evaluate((e) => ((e as HTMLElement).style.maxWidth = "180px"));
    expect(await row.evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(true);
    const r = await box(row);
    for (const tab of await tabs.all()) {
      const b = await box(tab);
      expect(b.x).toBeGreaterThanOrEqual(r.x - 0.5);
      expect(b.x + b.width).toBeLessThanOrEqual(r.x + r.width + 0.5);
    }
  });
});

/** Each page this pass owns, how to reach it, and its title. Meetings adopts the spec itself (CoS). */
// Home (the Dashboard section) is titled by the hour.
const GREETING = /^Good (morning|afternoon|evening)$/;
// A menu's own pages, and Settings' pages behind it (each with the way back above its title).
const PAGES: { name: string; title: string | RegExp; sub?: true }[] = [
  { name: "Agent", title: "Agent" },
  { name: "Dictation", title: "Dictation" },
  { name: "Dashboard", title: GREETING },
  { name: "Settings", title: "Settings" },
  { name: "General", title: "General", sub: true },
  { name: "About", title: "About", sub: true },
];

test.describe("cross-screen B: one page frame", () => {
  for (const [width, height] of [
    [1040, 720],
    [720, 600],
  ]) {
    test(`B (1, 2): every page starts at the same height, its title set the same way, at ${width}x${height}`, async ({ page }) => {
      await page.setViewportSize({ width, height });
      await openApp(page, AGENT);
      const starts: string[] = [];
      const titles: string[] = [];
      const subTitles: string[] = [];
      const type: string[] = [];
      for (const { name, title, sub } of PAGES) {
        await (sub ? goSettingsPage(page, name) : goSection(page, name));
        const h1 = page.getByTestId("page").getByRole("heading", { level: 1, name: title, exact: true });
        await expect(h1).toBeVisible();
        type.push(`${name}: ${(await style(h1, "font-family", "font-size", "font-weight", "letter-spacing", "line-height")).join(" ")}`);
        // What the column begins with: the way back on a Settings page, the page itself elsewhere.
        const first = sub ? page.getByRole("button", { name: "Back to Settings" }) : page.getByTestId("page");
        starts.push(`${name}: ${Math.round((await box(first)).y)}`);
        (sub ? subTitles : titles).push(`${name}: ${Math.round((await box(h1)).y)}`);
      }
      const distinct = (list: string[]) => new Set(list.map((s) => s.slice(s.indexOf(": ")))).size;
      expect(distinct(starts), starts.join("\n")).toBe(1);
      expect(distinct(titles), titles.join("\n")).toBe(1);
      expect(distinct(subTitles), subTitles.join("\n")).toBe(1);
      expect(distinct(type), type.join("\n")).toBe(1);
    });
  }

  test("B (1): the Dashboard has a page title, above its tabs", async ({ page }) => {
    await openApp(page, { ...AGENT, agent_dashboard_get: { tabs: [{ id: 1, name: "Notes", position: 0 }], blocks: [] } });
    await goSection(page, "Dashboard");
    const h1 = page.getByTestId("page").getByRole("heading", { level: 1, name: GREETING });
    await expect(h1).toHaveCount(1);
    const tabs = page.getByRole("tablist", { name: "Dashboard tabs" });
    await expect(tabs).toBeVisible();
    expect((await box(h1)).y).toBeLessThan((await box(tabs)).y);
  });

  test("B (1): Meetings' title takes the same type as every page title", async ({ page }) => {
    await openApp(page, AGENT);
    const props = ["font-family", "font-size", "font-weight", "letter-spacing", "line-height"];
    await goSettingsPage(page, "General");
    const general = await style(page.getByRole("heading", { level: 1, name: "General" }), ...props);
    await goSection(page, "Meetings");
    const meetings = await style(page.getByTestId("route-meetings").getByRole("heading", { level: 1 }).first(), ...props);
    expect(meetings).toEqual(general);
  });
});

/**
 * A button's look: height, radius, fill, weight and size. The fill is painted to a canvas and read
 * back as rgb, so the same colour compares equal however the browser serialises it (oklch at rest,
 * oklab mid-transition).
 */
function buttonLook(e: Element) {
  const s = getComputedStyle(e);
  const c = document.createElement("canvas").getContext("2d")!;
  c.fillStyle = s.backgroundColor;
  c.fillRect(0, 0, 1, 1);
  const fill = `rgba(${Array.from(c.getImageData(0, 0, 1, 1).data).join(",")})`;
  return [s.height, s.borderTopLeftRadius, fill, s.fontWeight, s.fontSize].join(" ");
}
/** The look of a shared button, read from a probe .w-btn put on the page beside the one tested. */
async function sharedButton(page: Page, variant: string, size = "") {
  await page.evaluate(([v, sz]) => {
    const b = document.createElement("button");
    b.className = `w-btn w-btn--${v}${sz ? ` w-btn--${sz}` : ""}`;
    b.dataset.probe = "";
    b.textContent = "Probe";
    document.querySelector("[data-testid=page]")!.appendChild(b);
  }, [variant, size] as const);
  const probe = page.locator("[data-probe]");
  const out = await probe.evaluate(buttonLook);
  await probe.evaluate((e) => e.remove());
  return out;
}
/** The tested button's look at rest: the pointer moved off it and any fill transition settled. */
async function expectLooksLike(page: Page, l: Locator, variant: string, size = "") {
  await page.mouse.move(0, 0);
  const shared = await sharedButton(page, variant, size);
  await expect.poll(() => l.evaluate(buttonLook)).toBe(shared);
}

test.describe("cross-screen C: one button", () => {
  test.use({ viewport: { width: 1040, height: 720 } });

  test("C (3): the Agent page's primary and plain buttons are the app's buttons", async ({ page }) => {
    await openApp(page, { ...AGENT, agent_state: { state: "off", badge: 0 } });
    await goSection(page, "Agent");
    // A status line's own action is the small primary (capture check).
    await expectLooksLike(page, page.getByRole("button", { name: "Turn on work mode" }), "primary", "sm");
    await page.getByRole("tab", { name: "Shortcuts" }).click();
    await expectLooksLike(page, page.getByRole("button", { name: "New shortcut" }), "secondary");
  });

  test("C (3): the Agent page's red button is the app's red button", async ({ page }) => {
    await openApp(page, SHORTCUTS);
    await goSection(page, "Agent");
    await page.getByRole("tab", { name: "Shortcuts" }).click();
    await page.getByRole("button", { name: "Delete expenses" }).click();
    await expectLooksLike(page, page.getByRole("button", { name: "Delete", exact: true }), "danger");
  });
});

/** The look of the shared empty state's title and body, from a probe .w-empty put on the page. */
async function sharedEmpty(page: Page) {
  return page.evaluate(() => {
    const d = document.createElement("div");
    d.className = "w-empty";
    d.innerHTML = '<p class="w-empty__title">T</p><p class="w-empty__body">B</p>';
    document.querySelector("[data-testid=page]")!.appendChild(d);
    const read = (e: Element) => {
      const s = getComputedStyle(e);
      return [s.fontSize, s.fontWeight, s.color, s.textAlign].join(" ");
    };
    const out = [read(d.children[0]), read(d.children[1])];
    d.remove();
    return out;
  });
}
const emptyLooks = async (title: Locator, body: Locator) =>
  Promise.all(
    [title, body].map((l) =>
      l.evaluate((e) => {
        const s = getComputedStyle(e);
        return [s.fontSize, s.fontWeight, s.color, s.textAlign].join(" ");
      }),
    ),
  );
const DASHBOARD_TABS = [
  { id: 1, name: "Notes", position: 0 },
  { id: 2, name: "Everything the agent keeps for you", position: 1 },
  { id: 3, name: "Garden timetable", position: 2 },
];

test.describe("cross-screen D: one empty state, one tab row, one heading scale", () => {
  test.use({ viewport: { width: 1040, height: 720 } });

  test("D (10): the Agent and Dashboard empty states are the app's empty state", async ({ page }) => {
    await openApp(page, { ...AGENT, agent_jobs_list: { schedules: [], jobs: [], spent_usd: 0, missed: [], spent_today_usd: 0, spend_cap_usd: 5 }, agent_requests_list: [], agent_dashboard_get: { tabs: [], blocks: [] } });
    await goSection(page, "Agent");
    const agent = await emptyLooks(page.getByText("Nothing here yet.", { exact: true }), page.getByText("Tell me what to do.", { exact: true }));
    // Size, weight and colour are the shared empty state's; a page's empty list reads from the left.
    const fromLeft = (await sharedEmpty(page)).map((look) => look.replace(/ center$/, " start"));
    expect(agent).toEqual(fromLeft);
    await goSection(page, "Dashboard");
    const empty = page.getByTestId("route-dashboard").locator(".dash-empty p");
    await expect(empty).toHaveCount(2);
    expect(await emptyLooks(empty.nth(0), empty.nth(1))).toEqual(fromLeft);
  });

  test("D (5, 6): the Dashboard's tabs wrap, never scroll, and are drawn like the Agent's", async ({ page }) => {
    await page.setViewportSize({ width: 720, height: 600 });
    await openApp(page, { ...AGENT, agent_dashboard_get: { tabs: DASHBOARD_TABS, blocks: [] } });
    await goSection(page, "Dashboard");
    const tabs = page.getByRole("tablist", { name: /dashboard/i }).getByRole("tab");
    await expect(tabs).toHaveCount(3);
    const row = tabs.first().locator("xpath=..");
    await row.evaluate((e) => ((e as HTMLElement).style.maxWidth = "260px"));
    expect(await row.evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(true);
    const r = await box(row);
    for (const tab of await tabs.all()) {
      const b = await box(tab);
      expect(b.x + b.width).toBeLessThanOrEqual(r.x + r.width + 0.5);
    }
    // Drawn alike: height, type and corners. Unselected against unselected (the last tab of each row):
    // the picked tab's weight is its own.
    const tabLook = (l: Locator) =>
      l.evaluate((e) => {
        const s = getComputedStyle(e);
        return [s.height, s.fontSize, s.fontWeight, s.borderTopLeftRadius].join(" ");
      });
    await row.evaluate((e) => ((e as HTMLElement).style.maxWidth = ""));
    const dashboardTab = await tabLook(tabs.last());
    await goSection(page, "Agent");
    await expect(page.getByRole("tab", { name: "Shortcuts" })).toHaveAttribute("aria-selected", "false");
    expect(await tabLook(page.getByRole("tab", { name: "Shortcuts" }))).toBe(dashboardTab);
  });

  test("D (7): group headings share one size, weight and colour: Settings, Dictation and Agent", async ({ page }) => {
    await openApp(page, AGENT);
    const look = (l: Locator) =>
      l.evaluate((e) => {
        const s = getComputedStyle(e);
        return [s.fontSize, s.fontWeight, s.color].join(" ");
      });
    await goSettingsPage(page, "General");
    const settings = await look(page.getByTestId("page").getByRole("heading", { level: 2 }).first());
    await goSection(page, "Agent");
    await page.getByTestId("job-row-J1").click();
    const agent = await look(page.locator(".agent-subhead").first());
    expect(agent).toBe(settings);
  });
});

test.describe("cross-screen: after the capture check", () => {
  test.use({ viewport: { width: 720, height: 600 } });

  test("with work mode off at 720, the status line and its button stay on one line", async ({ page }) => {
    await openApp(page, { ...AGENT, agent_state: { state: "off", badge: 0 } });
    await goSection(page, "Agent");
    const status = page.getByTestId("agent-status");
    await expect(status.getByRole("button", { name: "Turn on work mode" })).toBeVisible();
    // One line: no taller than its button, the small inline button (28px).
    expect((await box(status)).height).toBeLessThanOrEqual(30);
  });

  test("an empty Jobs tab starts its log link where the empty state starts", async ({ page }) => {
    await openApp(page, { ...AGENT, agent_jobs_list: { schedules: [], jobs: [], spent_usd: 0, missed: [], spent_today_usd: 0, spend_cap_usd: 5 }, agent_requests_list: [] });
    await goSection(page, "Agent");
    const line = await box(page.getByText("Tell me what to do.", { exact: true }));
    const link = await box(page.getByRole("button", { name: "Full activity log" }));
    expect(Math.abs(link.x - line.x)).toBeLessThanOrEqual(1);
  });
});

// Cross-screen, Meetings (CoS: Dict FE adopts the specs on the free files; MeetingView waits for t7).
test.describe("cross-screen: Meetings on the shared specs", () => {
  for (const [width, height] of [
    [1040, 720],
    [720, 600],
  ]) {
    test(`Meetings' title starts where every page title does, at ${width}x${height}`, async ({ page }) => {
      await page.setViewportSize({ width, height });
      await mockIpc(page, baseState());
      await openMeetings(page);
      const meetings = await box(page.getByTestId("route-meetings").getByRole("heading", { level: 1 }));
      await goSection(page, "Settings");
      const settings = await box(page.getByRole("heading", { level: 1, name: "Settings", exact: true }));
      expect(Math.round(meetings.y)).toBe(Math.round(settings.y));
    });
  }
});
