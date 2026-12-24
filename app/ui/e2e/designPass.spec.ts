import { expect, test, type Locator, type Page } from "@playwright/test";
import { calls, mockTauri, type Responses } from "./support/tauri";
import { AGENT, ASK, DICTATION, LIST, SCRIPT_ASK, step } from "./support/designFixtures";
import { goSection, goSettingsPage, menuPill, openMenu } from "./support/menu";

// The design pass (Dict FE, the CoS's punch list P1): each finding that is behaviour or layout, as a
// test. Notes: side-session-notes/dict-fe-design-pass-findings.md. Numbers are the findings' own.

async function openApp(page: Page, responses: Responses) {
  await mockTauri(page, responses);
  await page.goto("/");
  await expect(menuPill(page)).toBeVisible();
}
const box = async (l: Locator) => (await l.boundingBox())!;

/** What is painted behind and in an element: every background colour from the page down to it. */
const ground = (el: Locator) =>
  el.evaluate((e) => {
    const c = document.createElement("canvas").getContext("2d")!;
    const chain: Element[] = [];
    for (let n: Element | null = e; n; n = n.parentElement) chain.unshift(n);
    for (const n of chain) {
      c.fillStyle = getComputedStyle(n).backgroundColor;
      c.fillRect(0, 0, 1, 1);
    }
    return `rgb(${Array.from(c.getImageData(0, 0, 1, 1).data.slice(0, 3)).join(",")})`;
  });
/** One CSS colour on its own, as rgb and how opaque it is (0 to 255). */
const paint = (page: Page, css: string) =>
  page.evaluate((v) => {
    const c = document.createElement("canvas").getContext("2d")!;
    c.fillStyle = v;
    c.fillRect(0, 0, 1, 1);
    const [r, g, b, a] = c.getImageData(0, 0, 1, 1).data;
    return { rgb: `rgb(${r},${g},${b})`, alpha: a };
  }, css);

/** Contrast between a text colour and the ground painted under it (any colour space). */
async function contrast(page: Page, el: Locator) {
  const a = await el.evaluate((e) => getComputedStyle(e).color);
  const b = await ground(el);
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

test.describe("design pass at 720x600", () => {
  test.use({ viewport: { width: 720, height: 600 } });

  test("3: a script ask shows its code, one reason and one risky mark, with no repeated summary", async ({ page }) => {
    await openApp(page, { ...AGENT, agent_requests_list: [SCRIPT_ASK] });
    await goSection(page, "Agent");
    await page.getByTestId("job-row-J1").click();
    const card = page.getByTestId("request-toolu_02");
    await expect(card.locator(".agent-script")).toContainText("querySelectorAll");
    await expect(card.getByText("Asks because a script can read or change anything on the page, and send it elsewhere.")).toBeVisible();
    await expect(card.getByText("Risky action")).toHaveCount(1);
    await expect(card.locator("[data-risky='true']")).toHaveCount(0);
    await expect(card.locator(".agent-request__summary")).toHaveCount(0);
    // vc-dp-M1 ruling: nothing on the card vouches for the action input; this input is longer than the
    // card shows whole, so Allow waits for Show all.
    await expect(card.getByRole("button", { name: "Allow" })).toBeDisabled();
    await card.getByRole("button", { name: "Show all" }).click();
    await expect(card.getByRole("button", { name: "Allow" })).toBeEnabled();
  });

  test("4: the $2 pause's Stop and Continue have room between them", async ({ page }) => {
    await openApp(page, AGENT);
    await goSection(page, "Agent");
    await page.getByTestId("job-row-J2").click();
    const detail = page.getByTestId("job-detail");
    const stop = await box(detail.getByRole("button", { name: "Stop", exact: true }));
    const go = await box(detail.getByRole("button", { name: "Continue" }));
    expect(go.x - (stop.x + stop.width)).toBeGreaterThanOrEqual(8);
  });

  test("5: every keybind row keeps its keys and Change on one line, lined up", async ({ page }) => {
    await openApp(page, DICTATION);
    await goSection(page, "Dictation");
    await page.getByRole("navigation", { name: "Dictation settings" }).getByRole("button", { name: "Keybinds" }).click();
    const rows = page.getByRole("list", { name: /keybinds/i }).getByRole("listitem");
    await expect(rows).toHaveCount(3);
    const rights = new Set<number>();
    for (const row of await rows.all()) {
      const change = await box(row.getByRole("button", { name: "Change" }));
      const title = await box(row.locator("strong"));
      rights.add(Math.round(change.x + change.width));
      // Change sits on the row's first line, beside the title, not below it.
      expect(change.y).toBeLessThan(title.y + title.height);
    }
    expect(rights.size).toBe(1);
  });

  test("6: one spend line: today against the cap and the total against $50", async ({ page }) => {
    await openApp(page, { ...AGENT, agent_jobs_list: { ...LIST, spent_usd: 4.38, spent_today_usd: 0.52 } });
    await goSection(page, "Agent");
    const line = page.getByTestId("agent-spend");
    await expect(line).toContainText("Today $0.52 of $5.00 · Total $4.38 of $50.00");
    await expect(line.getByRole("button", { name: "Change cap" })).toBeVisible();
    await expect(page.getByText("Spent so far", { exact: false })).toHaveCount(0);
  });

  test("7: the Jobs tab counts the jobs that need you", async ({ page }) => {
    await openApp(page, AGENT);
    await goSection(page, "Agent");
    // J1 waits on an ask and J2 is paused at $2: both need you.
    await expect(page.getByRole("tab", { name: /Jobs/ })).toContainText("2");
  });

  test("9: an ask's Deny and Allow sit on the card's own background", async ({ page }) => {
    await openApp(page, AGENT);
    await goSection(page, "Agent");
    await page.getByTestId("job-row-J1").click();
    const card = page.locator(".aj-step__ask").first();
    const bar = card.locator(".agent-request__actions");
    // It stays at the card's foot while the ask scrolls, so it is a solid fill (nothing shows through
    // it), in the very colour the card sits on.
    const fill = await paint(page, await bar.evaluate((e) => getComputedStyle(e).backgroundColor));
    expect(fill.alpha).toBe(255);
    expect(fill.rgb).toBe(await ground(card));
    expect(await bar.evaluate((e) => getComputedStyle(e).backgroundImage)).toBe("none");
  });

  test("11: Apps to modes fits its card at 720, Remove and all", async ({ page }) => {
    await openApp(page, DICTATION);
    await goSection(page, "Dictation");
    await page.getByRole("navigation", { name: "Dictation settings" }).getByRole("button", { name: "Apps to modes" }).click();
    const wrap = page.locator(".ds-table-wrap");
    expect(await wrap.evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(true);
    const card = await box(wrap);
    for (const remove of await page.getByRole("button", { name: /^Remove the rule/ }).all()) {
      const b = await box(remove);
      expect(b.x + b.width).toBeLessThanOrEqual(card.x + card.width + 0.5);
    }
  });

  test("13: with work mode off, the Agent page offers to turn it on", async ({ page }) => {
    await openApp(page, { ...AGENT, agent_state: { state: "off", badge: 0 }, work_mode_set: null });
    await goSection(page, "Agent");
    await page.getByRole("button", { name: "Turn on work mode" }).click();
    await expect.poll(async () => (await calls(page, "work_mode_set")).map((c) => c.args)).toEqual([{ on: true }]);
  });

  test("14: startup settings live in General only; Dictation points there", async ({ page }) => {
    await openApp(page, DICTATION);
    await goSettingsPage(page, "General");
    await expect(page.getByRole("switch", { name: "Start Tellwright with Windows" })).toBeVisible();
    await expect(page.getByRole("switch", { name: "Start hidden" })).toBeVisible();
    await expect(page.getByRole("switch", { name: "Show tray icon" })).toBeVisible();
    // The tray switch was the Advanced page's only one, so that page is gone.
    await goSection(page, "Settings");
    await expect(page.getByRole("navigation", { name: "Settings" }).getByRole("button", { name: /^Advanced/ })).toHaveCount(0);
    await goSection(page, "Dictation");
    await page.getByRole("navigation", { name: "Dictation settings" }).getByRole("button", { name: "Models and work mode" }).click();
    await expect(page.getByRole("switch", { name: "Start Tellwright with Windows" })).toHaveCount(0);
    await page.getByRole("button", { name: "Startup options are in General" }).click();
    await expect(page.getByRole("heading", { level: 1, name: "General" })).toBeVisible();
  });

  test("17: a step with nothing more to show has nothing to unfold", async ({ page }) => {
    await openApp(page, {
      ...AGENT,
      agent_job_steps: [step(1, "tool", { title: "Opened a web page", result_summary: "transit.example.com" })],
    });
    await goSection(page, "Agent");
    await page.getByTestId("job-row-J4").click();
    const row = page.getByTestId("job-steps").locator(":scope > li").first();
    await expect(row).toContainText("transit.example.com");
    await expect(row.locator("[aria-expanded]")).toHaveCount(0);
  });
});

test.describe("design pass at 1040x720", () => {
  test.use({ viewport: { width: 1040, height: 720 } });

  test("15: every section uses the same page column", async ({ page }) => {
    await openApp(page, DICTATION);
    const edges: [number, number][] = [];
    for (const [open, root] of [
      [() => goSection(page, "Agent"), page.getByTestId("route-agent")],
      [() => goSection(page, "Dictation"), page.getByTestId("route-dictation")],
      [() => goSettingsPage(page, "General"), page.getByTestId("page").locator(":scope > *").last()],
    ] as const) {
      await open();
      const b = await box(root);
      edges.push([Math.round(b.x), Math.round(b.x + b.width)]);
    }
    expect(new Set(edges.map((e) => e.join(","))).size).toBe(1);
  });

  // d149: test 16 (Settings › Models' title) went with that page; the old speech engine is gone.

  test("P3: the Dictation pages are labelled Dictation, not Settings", async ({ page }) => {
    await openApp(page, DICTATION);
    await goSection(page, "Dictation");
    await expect(page.getByRole("heading", { level: 1, name: "Dictation", exact: true })).toBeVisible();
  });

  test("P3: Apps to modes: Add a rule lines up with the title, Add is its own size, Mode has a placeholder", async ({ page }) => {
    await openApp(page, DICTATION);
    await goSection(page, "Dictation");
    await page.getByRole("navigation", { name: "Dictation settings" }).getByRole("button", { name: "Apps to modes" }).click();
    const title = await box(page.getByRole("heading", { level: 1, name: "Apps to modes" }));
    const addRule = await box(page.getByRole("button", { name: "Add a rule" }));
    expect(Math.abs(addRule.y - title.y)).toBeLessThanOrEqual(8);
    const add = await box(page.getByRole("button", { name: "Add", exact: true }));
    expect(add.width).toBeLessThan(160);
    await expect(page.getByRole("combobox", { name: "Mode" })).toHaveAttribute("placeholder", /.+/);
  });

  test("the microphone list opens whole, out of its card", async ({ page }) => {
    const mics = [
      { index: "default", name: "Default", is_default: true },
      { index: "usb", name: "USB headset", is_default: false },
      { index: "cam", name: "Webcam mic", is_default: false },
    ];
    await openApp(page, { ...DICTATION, get_available_microphones: mics });
    await goSettingsPage(page, "General");
    await page.getByRole("combobox", { name: "Microphone" }).click();
    await expect(page.getByRole("option")).toHaveCount(mics.length);
    // What is under each option's middle is that option: nothing has cut the list off. Without
    // scrolling to it first, which a click would do and a mouse can't.
    const hidden = await page.getByRole("option").evaluateAll((all) =>
      all
        .filter((o) => {
          const r = o.getBoundingClientRect();
          return !o.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
        })
        .map((o) => o.textContent),
    );
    expect(hidden).toEqual([]);
  });

  test("P3: About has one About heading", async ({ page }) => {
    await openApp(page, { ...DICTATION, "plugin:app|version": "0.1.0" });
    await goSettingsPage(page, "About");
    await expect(page.getByRole("heading", { name: "About", exact: true })).toHaveCount(1);
  });

  test("P3: the job page's fold control reads Expand all / Collapse all", async ({ page }) => {
    await openApp(page, AGENT);
    await goSection(page, "Agent");
    await page.getByTestId("job-row-J4").click();
    await page.getByRole("button", { name: "Expand all" }).click();
    await expect(page.getByRole("button", { name: "Collapse all" })).toBeVisible();
  });

  test("P3: the activity log's heading outranks its empty state", async ({ page }) => {
    await openApp(page, AGENT);
    await goSection(page, "Agent");
    await page.getByRole("button", { name: "Full activity log" }).click();
    const size = (l: Locator) => l.evaluate((e) => parseFloat(getComputedStyle(e).fontSize));
    const heading = await size(page.getByRole("heading", { name: "Full activity log" }));
    const empty = await size(page.getByText("No activity yet"));
    expect(heading).toBeGreaterThan(empty);
  });

  test("P3: body copy wraps without a lone last word", async ({ page }) => {
    await openApp(page, DICTATION);
    await goSection(page, "Dictation");
    const wrap = (p: Locator) =>
      p.evaluate((e) => getComputedStyle(e).textWrap || getComputedStyle(e).getPropertyValue("text-wrap-style"));
    expect(await wrap(page.getByTestId("route-dictation").locator(".w-lede"))).toContain("pretty");
    await page.getByRole("navigation", { name: "Dictation settings" }).getByRole("button", { name: "Keybinds" }).click();
    expect(await wrap(page.locator(".ds-head p").first())).toContain("pretty");
  });
});

for (const scheme of ["light", "dark"] as const) {
  test(`12: the sidebar badge's number reads at 4.5:1 or better (${scheme})`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme });
    await openApp(page, AGENT);
    const badge = (await openMenu(page)).getByRole("button", { name: /^Agent/ }).locator("span[aria-hidden]").last();
    await expect(badge).toHaveText("3");
    expect(await contrast(page, badge)).toBeGreaterThanOrEqual(4.5);
  });
}

/**
 * Design pass 1 (CoS ruling after the orchestrator's review): every tab in a row of tabs is wholly
 * visible, never clipped or scrolled out of sight; a row that doesn't fit wraps, each line aligned,
 * with one gap between lines.
 */
async function expectTabsFullyVisible(page: Page, tabs: Locator) {
  const vw = page.viewportSize()!.width;
  const count = await tabs.count();
  expect(count).toBeGreaterThan(1);
  const row = tabs.first().locator("xpath=..");
  expect(await row.evaluate((e) => e.scrollWidth <= e.clientWidth && e.scrollHeight <= e.clientHeight)).toBe(true);
  const r = await box(row);
  const boxes = [];
  for (const tab of await tabs.all()) {
    const b = await box(tab);
    expect(b.x).toBeGreaterThanOrEqual(0);
    expect(b.x + b.width).toBeLessThanOrEqual(vw);
    expect(b.x).toBeGreaterThanOrEqual(r.x - 0.5);
    expect(b.x + b.width).toBeLessThanOrEqual(r.x + r.width + 0.5);
    boxes.push(b);
  }
  // Wrapped lines are tidy: one top per line, and the same gap between lines.
  const tops = [...new Set(boxes.map((b) => Math.round(b.y)))].sort((a, b) => a - b);
  const h = Math.round(boxes[0].height);
  const gaps = tops.slice(1).map((t, k) => t - tops[k] - h);
  expect(new Set(gaps).size).toBeLessThanOrEqual(1);
  for (const g of gaps) expect(g).toBeGreaterThanOrEqual(2);
}

for (const width of [720, 1040]) {
  test.describe(`design pass 1: tabs at ${width}`, () => {
    test.use({ viewport: { width, height: 700 } });

    test("every Dictation page's row is wholly visible", async ({ page }) => {
      await openApp(page, DICTATION);
      await goSection(page, "Dictation");
      const list = page.getByRole("navigation", { name: "Dictation settings" });
      const rows = list.getByRole("button");
      // The two modes, then the five pages behind the home page.
      await expect(rows).toHaveCount(7);
      const pages = ["Your words", "Rulesheet", "Apps to modes", "Keybinds", "Models and work mode"];
      for (const name of pages) await expect(list.getByRole("button", { name: new RegExp(`^${name}`) })).toBeVisible();
      expect(await list.evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(true);
      const l = await box(list);
      let below = 0;
      for (const row of await rows.all()) {
        const b = await box(row);
        expect(b.x).toBeGreaterThanOrEqual(Math.max(0, l.x - 0.5));
        expect(b.x + b.width).toBeLessThanOrEqual(Math.min(width, l.x + l.width + 0.5));
        expect(await row.evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(true);
        // One row under another, never over it.
        expect(b.y).toBeGreaterThanOrEqual(below - 0.5);
        below = b.y + b.height;
      }
      // The page a row opens says where you are, with the way back.
      await rows.last().click();
      await expect(page.getByRole("heading", { level: 1, name: "Models and work mode" })).toBeVisible();
      const back = await box(page.getByTestId("route-dictation").getByRole("button", { name: "Back" }));
      expect(back.x).toBeGreaterThanOrEqual(0);
      expect(back.x + back.width).toBeLessThanOrEqual(width);
    });

    test("every Agent tab is wholly visible", async ({ page }) => {
      await openApp(page, AGENT);
      await goSection(page, "Agent");
      await expectTabsFullyVisible(page, page.getByRole("tab"));
    });
  });
}

test.describe("design pass 7 (CoS ruling): the counts say what they count", () => {
  test.use({ viewport: { width: 720, height: 600 } });

  test("the header counts the jobs that need you, once; the badge is the things that need you", async ({ page }) => {
    // J1 waits on one ask and J2 is paused at $2: 2 jobs need you. #11 live test F4 (CoS): the ask is
    // J1's reason, so it isn't counted again as "1 action waiting". The core's badge (3) also counts
    // the unseen result.
    await openApp(page, AGENT);
    await goSection(page, "Agent");
    await expect(page.getByTestId("agent-status")).toHaveText("2 jobs need you");
    await expect(page.getByRole("tab", { name: /Jobs/ })).toContainText("2");
    const agent = (await openMenu(page)).getByRole("button", { name: /^Agent/ });
    await expect(agent).toHaveAccessibleName("Agent, 3 things need you");
    await expect(agent.locator("span[aria-hidden='true'][title]")).toHaveAttribute("title", "3 things need you");
  });
});

test.describe("#11, from the orchestrator's live test of #10", () => {
  test.use({ viewport: { width: 720, height: 600 } });

  test("(a) an ask whose card shows the whole action has Allow enabled at once, unknown actions too", async ({ page }) => {
    const unknown = {
      ...ASK,
      id: "toolu_77",
      tool: "mcp__browseros__drag_and_drop",
      summary: 'Use the browser: drag and drop "#card-7" to "#done"',
      detail: JSON.stringify({ from: "#card-7", to: "#done" }),
      element: null,
      element_unknown: true,
      risky: true,
    };
    await openApp(page, { ...AGENT, agent_requests_list: [unknown] });
    await goSection(page, "Agent");
    await page.getByTestId("job-row-J1").click();
    const card = page.getByTestId("request-toolu_77");
    await expect(card.getByRole("button", { name: "Show all" })).toHaveCount(0);
    await expect(card.getByRole("button", { name: "Allow" })).toBeEnabled();
  });

  test("(a) a card that hides part of the action still waits for Show all, then Allow", async ({ page }) => {
    // A long detail (a whole reply) is behind Show all, so Allow waits for it.
    const hidden = {
      ...ASK,
      id: "toolu_78",
      summary: "Type a reply into #reply",
      detail: JSON.stringify({ selector: "#reply", text: "See you Friday, and thanks for the notes. ".repeat(8) }),
    };
    await openApp(page, { ...AGENT, agent_requests_list: [hidden] });
    await goSection(page, "Agent");
    await page.getByTestId("job-row-J1").click();
    const card = page.getByTestId("request-toolu_78");
    await expect(card.getByRole("button", { name: "Allow" })).toBeDisabled();
    await card.getByRole("button", { name: "Show all" }).click();
    await expect(card.getByRole("button", { name: "Allow" })).toBeEnabled();
  });

  test("(a, Agent AI's P0) a short detail the summary doesn't spell out shows on the card, so Allow is live", async ({ page }) => {
    const tabs = {
      ...ASK,
      id: "toolu_79",
      tool: "mcp__browseros__tabs",
      summary: "Open a new tab: en.wikipedia.org/wiki/Main_Page",
      detail: JSON.stringify({ action: "new", url: "https://en.wikipedia.org/wiki/Main_Page" }),
    };
    await openApp(page, { ...AGENT, agent_requests_list: [tabs] });
    await goSection(page, "Agent");
    await page.getByTestId("job-row-J1").click();
    const card = page.getByTestId("request-toolu_79");
    await expect(card).toContainText("Open a new tab: en.wikipedia.org/wiki/Main_Page");
    await expect(card.locator(".agent-request__detail")).toContainText("https://en.wikipedia.org/wiki/Main_Page");
    await expect(card.getByRole("button", { name: "Show all" })).toHaveCount(0);
    await expect(card.getByRole("button", { name: "Allow" })).toBeEnabled();
  });

  test("(vc-dp-M1) a summary never vouches for the input: \"eve\" is shown even beside \"steve\"", async ({ page }) => {
    const probe = { ...ASK, id: "toolu_80", tool: "mcp__browseros__send", summary: "Message steve", detail: JSON.stringify({ to: "eve" }) };
    await openApp(page, { ...AGENT, agent_requests_list: [probe] });
    await goSection(page, "Agent");
    await page.getByTestId("job-row-J1").click();
    const card = page.getByTestId("request-toolu_80");
    await expect(card.locator(".agent-request__detail")).toContainText('{"to":"eve"}');
    await expect(card.getByRole("button", { name: "Allow" })).toBeEnabled();
  });

  for (const [reason, why] of [
    ["work_mode_off", "because work mode was off"],
    ["whisper_closed", "because Tellwright was closed"],
  ] as const) {
    test(`(6) a missed run says why when the core knows: ${reason}`, async ({ page }) => {
      const at7 = new Date();
      at7.setHours(7, 0, 0, 0);
      await openApp(page, {
        ...AGENT,
        agent_jobs_list: { ...LIST, missed: [{ schedule_id: 4, text: "Stretch break", due_at: at7.toISOString(), reason }] },
        agent_wake_get: true,
      });
      await goSection(page, "Agent");
      await expect(page.getByRole("region", { name: "Missed scheduled jobs" })).toContainText(`Didn’t run at 7:00 AM ${why}: Stretch break`);
    });
  }

  test("(5, 6) a missed run's line names no cause it can't know, and has no stray full stop", async ({ page }) => {
    const at7 = new Date();
    at7.setHours(7, 0, 0, 0);
    await openApp(page, {
      ...AGENT,
      agent_jobs_list: { ...LIST, missed: [{ schedule_id: 3, text: "Send me my timetable as a reminder.", due_at: at7.toISOString() }] },
      agent_wake_get: true,
    });
    await goSection(page, "Agent");
    const notices = page.getByRole("region", { name: "Missed scheduled jobs" });
    // (6) The core doesn't record why yet (Whisper may have been on with work mode off), so the line
    // says only that it didn't run, and when; (5) nothing follows the job's own full stop.
    await expect(notices).toContainText("Didn’t run at 7:00 AM: Send me my timetable as a reminder.");
    await expect(notices).not.toContainText("Tellwright was off");
    await expect(notices).not.toContainText("., ");
  });
});

/* ---- The overlay -------------------------------------------------------------------------- */

/** The speech and writing features, both on this PC. */
const HERE = ["final_speech", "writing"].map((feature) => ({ feature, choice: { source: "local" }, runs_on: { local: true, name: "This PC" } }));
async function openOverlay(page: Page) {
  await mockTauri(page, { get_keybinds: AGENT.get_keybinds, get_ai_config: { features: HERE } }, "overlay");
  await page.goto("/overlay.html");
  await page.waitForFunction(() => {
    const w = window as unknown as { __mock: { listeners: Record<string, number[]> } };
    return (w.__mock.listeners.overlay ?? []).length > 0;
  });
}
async function fire(page: Page, ...evs: Record<string, unknown>[]) {
  await page.evaluate((list) => {
    const w = window as unknown as Record<string, unknown> & { __mock: { listeners: Record<string, number[]> } };
    // StrictMode registers twice in dev; the last listener is the live one.
    const live = (w.__mock.listeners.overlay ?? []).slice(-1);
    for (const payload of list) for (const id of live) (w[`_${id}`] as (e: unknown) => void)?.({ event: "overlay", id: 0, payload });
  }, evs);
}
const SHOW = { type: "Show", placement: "centered" };

test.describe("design pass: the overlay", () => {
  test("2: the comment field fits inside its card", async ({ page }) => {
    await openOverlay(page);
    await fire(page, SHOW, { type: "DraftChunk", text: "Dear Alex, could we meet on Friday?" }, { type: "DraftDone" }, { type: "Commenting", on: true });
    const field = page.getByRole("textbox", { name: "What should change?" });
    await expect(field).toBeVisible();
    const [f, card] = await field.evaluate((e) => {
      const c = e.closest(".w-glass")!.getBoundingClientRect();
      const r = e.getBoundingClientRect();
      return [r.right, c.right - parseFloat(getComputedStyle(e.closest(".w-glass")!).borderRightWidth)];
    });
    expect(f).toBeLessThanOrEqual(card + 0.5);
  });

  test("P3: the agent pill says Send and Cancel like every other pill", async ({ page }) => {
    await openOverlay(page);
    await fire(page, SHOW, { type: "AgentStart" });
    const pill = page.locator(".wo-pill");
    await expect(pill).toContainText("Send");
    await expect(pill).toContainText("Cancel");
    await expect(pill).not.toContainText("send");
  });

  test("P3: a draft's key hints sit at the pill's near end, where the text goes at the far end", async ({ page }) => {
    await openOverlay(page);
    await fire(page, SHOW, { type: "DraftChunk", text: "Dear Alex," }, { type: "DraftDone" });
    // The style is in the card's own head.
    await expect(page.locator(".wo-head")).toContainText("style");
    const pill = page.locator(".wo-pill");
    const where = page.getByTestId("overlay-where");
    await expect(where).toHaveText("On this PC");
    // Measured once the card has stopped growing.
    await page.waitForFunction(() =>
      document.getAnimations().every((a) => a.effect?.getTiming().iterations === Infinity || a.playState !== "running"),
    );
    const [w, p, hint] = [await box(where), await box(pill), await box(pill.locator(".wo-hint").last())];
    const pad = await pill.evaluate((e) => parseFloat(getComputedStyle(e).paddingRight));
    // Hints first, the place at the far end: a wide gap between them.
    expect(Math.abs(p.x + p.width - pad - (w.x + w.width))).toBeLessThanOrEqual(1);
    expect(w.x - (hint.x + hint.width)).toBeGreaterThan(40);
  });
});
