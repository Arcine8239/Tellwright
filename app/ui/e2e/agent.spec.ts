import { expect, test, type Page } from "@playwright/test";
import { goSection, menuPill, openMenu } from "./support/menu";
import {
  calls,
  emit,
  mockTauri,
  respond,
  type Responses,
} from "./support/tauri";

// t8 Task 3 (G3-ICON): the agent icon window, its quick select, and the agent panel in the main
// window, against mocked IPC (the agent_* commands are stubs until t8 Task 2).

const ICON = "/agent-icon.html"; // the page the core's agent-icon window loads (tauri.conf.json)
const OFF = { state: "off", badge: 0, detail: null };
// The core couldn't answer at all: not the same as work mode being off.
const UNREACHABLE = { __error: "sidecar not running" };
const IDLE = { state: "idle", badge: 0 };

const REQUESTS = [
  {
    id: "toolu_01",
    job: "job-1",
    tool: "click",
    summary: 'Click "Log in" on club.example.com',
    created_at: new Date(Date.now() - 5 * 60_000).toISOString(),
    stale: false,
  },
  {
    id: "toolu_02",
    job: "job-2",
    tool: "fill",
    summary: `Type a reply into the message box: ${"long words ".repeat(60)}end of reply`,
    created_at: new Date(Date.now() - 30 * 3_600_000).toISOString(),
    stale: true,
  },
];

const icon = (page: Page) => page.getByRole("button", { name: /^Agent/ });

/** How many clickable rects the icon window last reported to the core (null before any). */
const reportedRects = async (page: Page) => {
  const sent = (await calls(page, "plugin:event|emit")).filter((c) => c.args.event === "agent-icon-rects");
  const last = sent[sent.length - 1]?.args.payload as { rects: unknown[] } | undefined;
  return last ? last.rects.length : null;
};

// The agent's program is on the PC, so the page's download card has nothing to offer and isn't shown.
const PROGRAM_HERE = {
  folder: "C:\\Users\\you\\Whisper-models",
  models: [{ name: "Agent program", licence: "Anthropic", source_page: "https://example.invalid", bytes: 188_000_000, present: true }],
  left_bytes: 0, need_bytes: 0, free_bytes: 189_000_000_000, memory_enough: true, space_enough: true,
  download: { set: null, state: "idle", reason: null, done_bytes: 0, total_bytes: 0, speech_ready: false },
};

async function openPanel(page: Page, responses: Responses) {
  await mockTauri(page, { agent_state: IDLE, models_plan: PROGRAM_HERE, ...responses });
  await page.goto("/");
  await goSection(page, "Agent");
  await expect(page.getByTestId("route-agent")).toBeVisible();
}

/**
 * t6-31: approvals live in their job's detail. Opens the job an ask waits on (back to the list first
 * if another job is open) and gives the ask's card.
 */
async function ask(page: Page, id: string) {
  const card = page.getByTestId(`request-${id}`);
  if (await card.isVisible()) return card;
  const back = page.getByRole("button", { name: "Jobs", exact: true });
  if (await back.isVisible()) await back.click();
  await page.locator(`[data-asks~="${id}"]`).click();
  return card;
}

/** t6-31: the flat activity log, from the end of the Jobs list. */
async function openActivity(page: Page) {
  await page.getByRole("button", { name: "Full activity log" }).click();
}

test.describe("agent icon", () => {
  test("not rendered when work mode is off", async ({ page }) => {
    await mockTauri(page, { agent_state: OFF }, "agent-icon");
    await page.goto(ICON);
    await expect(page.getByTestId("agent-icon-root")).toBeAttached();
    await expect(icon(page)).toHaveCount(0);
    await expect.poll(() => reportedRects(page)).toBe(0);
  });

  test("reports its clickable areas so the rest of the window lets clicks through", async ({ page }) => {
    await mockTauri(page, { agent_state: IDLE }, "agent-icon");
    await page.goto(ICON);
    await expect(icon(page)).toBeVisible();
    await expect.poll(() => reportedRects(page)).toBe(1);
    await icon(page).click();
    await expect.poll(() => reportedRects(page)).toBeGreaterThan(1);
  });

  test("shows idle, busy and waiting, with the badge count", async ({
    page,
  }) => {
    await mockTauri(page, { agent_state: IDLE }, "agent-icon");
    await page.goto(ICON);
    await expect(icon(page)).toHaveAttribute("data-state", "idle");
    await expect(icon(page)).toHaveAccessibleName("Agent, idle");

    await emit(page, "agent", { type: "State", state: "busy", badge: 0 });
    await expect(icon(page)).toHaveAttribute("data-state", "busy");
    await expect(icon(page)).toHaveAccessibleName("Agent, working");

    await emit(page, "agent", { type: "State", state: "waiting", badge: 2 });
    await expect(icon(page)).toHaveAttribute("data-state", "waiting");
    await expect(page.getByTestId("agent-badge")).toHaveText("2");
    await expect(page.getByRole("status")).toHaveText(
      "Agent, 2 requests waiting for your OK",
    );
    await expect(icon(page)).toHaveAccessibleName(
      "Agent, 2 requests waiting for your OK",
    );

    await emit(page, "agent", { type: "State", state: "waiting", badge: 14 });
    await expect(page.getByTestId("agent-badge")).toHaveText("9+");
  });

  test("state off is not rendered", async ({ page }) => {
    await mockTauri(
      page,
      { agent_state: { state: "off", badge: 0, detail: null } },
      "agent-icon",
    );
    await page.goto(ICON);
    await expect(page.getByTestId("agent-icon-root")).toBeAttached();
    await expect(icon(page)).toHaveCount(0);
    await expect.poll(() => reportedRects(page)).toBe(0);
  });

  test("state error shows the icon in its error look", async ({ page }) => {
    await mockTauri(
      page,
      { agent_state: { state: "error", badge: 0, detail: "Node not found" } },
      "agent-icon",
    );
    await page.goto(ICON);
    await expect(icon(page)).toHaveAttribute("data-state", "error");
    await expect(icon(page)).toHaveAccessibleName(
      "Agent, needs attention: Node not found",
    );
  });

  test("hides when work mode turns off and returns when it turns on", async ({
    page,
  }) => {
    await mockTauri(page, { agent_state: IDLE }, "agent-icon");
    await page.goto(ICON);
    await expect(icon(page)).toBeVisible();
    await emit(page, "agent", {
      type: "State",
      state: "off",
      badge: 0,
      detail: null,
    });
    await expect(icon(page)).toHaveCount(0);
    await emit(page, "agent", {
      type: "State",
      state: "idle",
      badge: 0,
      detail: null,
    });
    await expect(icon(page)).toBeVisible();
  });
});

const quick = (page: Page) => page.getByRole("dialog", { name: "Agent actions" });
const TASK = { job: "job-9", thread: "th-9", title: "Compare three monitors", step: "Reading prices", waiting: false };
const CHAT = { thread: "th-8", title: "Email the table to Sam", status: "needs_you", at: new Date().toISOString() };
const READ = { running: [TASK], recent: [CHAT], waiting: 1 };

test.describe("quick select", () => {
  test.beforeEach(async ({ page }) => {
    await mockTauri(
      page,
      {
        agent_state: IDLE,
        agent_quick_read: READ,
        agent_dashboard_get: {
          tabs: [{ id: 3, name: "Notes", position: 0 }],
          blocks: [],
        },
        agent_dashboard_apply: 7,
        meeting_start: 1,
      },
      "agent-icon",
    );
    await page.goto(ICON);
  });

  test("clicking the icon opens it; Escape closes it and the icon has focus again", async ({ page }) => {
    await icon(page).click();
    await expect(quick(page)).toContainText("Compare three monitors");
    await expect(quick(page)).toContainText("Reading prices");
    await page.keyboard.press("Escape");
    await expect(quick(page)).toHaveCount(0);
    await expect(icon(page)).toBeFocused();
  });

  test("works from the keyboard", async ({ page }) => {
    await icon(page).focus();
    await page.keyboard.press("Enter");
    // vc-dl-agent-icon-M1: focus lands inside, never on Talk, which opens the microphone.
    const first = quick(page).getByRole("button", { name: "Open chat" });
    await expect(first).toBeFocused();
    await page.keyboard.press("End");
    await expect(quick(page).getByRole("button", { name: "Start meeting notes" })).toBeFocused();
    await page.keyboard.press("ArrowDown");
    await expect(first).toBeFocused();
  });

  test("needs your yes opens that chat in the main window and approves nothing", async ({ page }) => {
    await icon(page).click();
    await quick(page).getByRole("button", { name: /Email the table to Sam/ }).click();
    expect(await calls(page, "show_main_window_command")).toHaveLength(1);
    const emits = await calls(page, "plugin:event|emit");
    expect(emits.filter((c) => c.args.event === "agent-open-panel").map((c) => c.args.payload)).toEqual([
      { chat: true, thread: "th-8" },
    ]);
    expect(await calls(page, "agent_request_decide")).toHaveLength(0);
    await expect(quick(page)).toHaveCount(0);
  });

  test("a double click opens the current task's chat", async ({ page }) => {
    await icon(page).dblclick();
    await expect
      .poll(async () =>
        (await calls(page, "plugin:event|emit")).filter((c) => c.args.event === "agent-open-panel").map((c) => c.args.payload),
      )
      .toEqual([{ chat: true, thread: "th-9" }]);
    await expect(quick(page)).toHaveCount(0);
  });

  test("Stop stops the running task; Talk asks the core for the microphone", async ({ page }) => {
    await icon(page).click();
    await quick(page).getByRole("button", { name: "Stop" }).click();
    expect((await calls(page, "agent_job_stop")).map((c) => c.args)).toEqual([{ job: "job-9" }]);
    await quick(page).getByRole("button", { name: "Talk to the agent" }).click();
    expect((await calls(page, "plugin:event|emit")).filter((c) => c.args.event === "agent-talk")).toHaveLength(1);
  });

  test("new note adds a note block to the Notes tab", async ({ page }) => {
    await icon(page).click();
    await quick(page).getByRole("button", { name: "New note" }).click();
    await expect
      .poll(async () =>
        (await calls(page, "agent_dashboard_apply")).map((c) => c.args.op),
      )
      .toEqual([
        { op: "add_block", tab: 3, block_type: "note", fields: { body: "" } },
      ]);
  });

  test("start a timer offers presets and adds a timer to a new Actions tab", async ({
    page,
  }) => {
    await icon(page).click();
    await quick(page).getByRole("button", { name: "Start a timer" }).click();
    await quick(page).getByRole("button", { name: "10 minutes" }).click();
    await expect
      .poll(async () => (await calls(page, "agent_dashboard_apply")).length)
      .toBe(2);
    const [tab, block] = (await calls(page, "agent_dashboard_apply")).map(
      (c) => c.args.op as Record<string, any>,
    );
    expect(tab).toEqual({ op: "create_tab", name: "Actions" });
    expect(block).toMatchObject({
      op: "add_block",
      tab: 7,
      block_type: "timer",
      fields: { label: "10 minute timer", seconds: 600 },
    });
    expect(Date.parse(block.fields.started_at)).not.toBeNaN();
  });

  test("start meeting notes calls meeting_start", async ({ page }) => {
    await icon(page).click();
    await quick(page).getByRole("button", { name: "Start meeting notes" }).click();
    await expect
      .poll(async () => (await calls(page, "meeting_start")).length)
      .toBe(1);
  });
});

test.describe("agent panel", () => {
  test("lists requests; allow and deny call agent_request_decide", async ({
    page,
  }) => {
    await openPanel(page, {
      agent_state: { state: "waiting", badge: 2 },
      agent_requests_list: REQUESTS,
      agent_request_decide: null,
    });
    const first = await ask(page, "toolu_01");
    await expect(first).toContainText("Log in");
    const stale = await ask(page, "toolu_02");
    await expect(stale).toContainText("Waiting over a day");

    await respond(page, "agent_requests_list", [REQUESTS[1]]);
    await (await ask(page, "toolu_01")).getByRole("button", { name: "Allow" }).click();
    await expect(first).toHaveCount(0);
    await respond(page, "agent_requests_list", []);
    await (await ask(page, "toolu_02")).getByRole("button", { name: "Deny" }).click();
    await expect(stale).toHaveCount(0);

    expect(
      (await calls(page, "agent_request_decide")).map((c) => c.args),
    ).toEqual([
      { id: "toolu_01", allow: true },
      { id: "toolu_02", allow: false },
    ]);
    await expect(page.getByText("Nothing here yet.")).toBeVisible();
  });

  test("a long summary is clamped and can be shown in full", async ({
    page,
  }) => {
    await openPanel(page, { agent_requests_list: REQUESTS });
    const row = await ask(page, "toolu_02");
    await row.getByRole("button", { name: "Show all" }).click();
    await expect(row.getByText("end of reply", { exact: false })).toBeVisible();
    await expect(row.getByRole("button", { name: "Show less" })).toBeVisible();
  });

  test("a new request event refreshes the list", async ({ page }) => {
    await openPanel(page, { agent_requests_list: [] });
    await expect(page.getByText("Nothing here yet.")).toBeVisible();
    await respond(page, "agent_requests_list", [REQUESTS[0]]);
    await emit(page, "agent", { type: "Request", id: "toolu_01" });
    await expect(await ask(page, "toolu_01")).toBeVisible();
  });

  test("shows the activity log", async ({ page }) => {
    await openPanel(page, {
      agent_log: [
        {
          id: 2,
          job: "job-1",
          at: new Date().toISOString(),
          text: "Opened club.example.com",
        },
        {
          id: 1,
          job: "job-1",
          at: new Date().toISOString(),
          text: "Started on Haiku",
        },
      ],
    });
    await openActivity(page);
    await expect(page.getByText("Opened club.example.com")).toBeVisible();
    await expect(page.getByText("Started on Haiku")).toBeVisible();
    expect((await calls(page, "agent_log"))[0].args).toEqual({ limit: 100 });
  });

  test("shows schedules and late runs", async ({ page }) => {
    await openPanel(page, {
      agent_jobs_list: {
        schedules: [
          {
            id: 1,
            text: "Check my timetable",
            every: "daily",
            next_run: new Date(Date.now() + 3_600_000).toISOString(),
          },
        ],
        jobs: [
          {
            id: "job-9",
            text: "Fetch the weather",
            status: "queued",
            created_at: new Date().toISOString(),
            due_at: new Date(Date.now() - 600_000).toISOString(),
            late: true,
          },
        ],
      },
    });
    await page.getByRole("tab", { name: "Scheduled" }).click();
    await expect(page.getByText("Check my timetable")).toBeVisible();
    const late = page.getByTestId("job-job-9");
    await expect(late).toContainText("Fetch the weather");
    await expect(late).toContainText("Late");
  });

  test("the ask box sends a job", async ({ page }) => {
    await openPanel(page, { agent_job_send: null });
    const ask = page.getByRole("textbox", { name: "Ask the agent" });
    await ask.fill("fetch the bus times");
    await ask.press("Enter");
    expect((await calls(page, "agent_job_send")).map((c) => c.args)).toEqual([
      { text: "fetch the bus times" },
    ]);
    await expect(ask).toHaveValue("");
  });

  test("with work mode off the panel says so and the ask box is disabled", async ({
    page,
  }) => {
    await openPanel(page, {
      agent_state: OFF,
      agent_requests_list: [REQUESTS[0]],
    });
    await expect(page.getByTestId("agent-status")).toContainText(
      "Work mode is off",
    );
    await expect(
      page.getByRole("textbox", { name: "Ask the agent" }),
    ).toBeDisabled();
    // Requests stay answerable: the core keeps the answer until the agent resumes.
    await expect((await ask(page, "toolu_01")).getByRole("button", { name: "Allow" })).toBeEnabled();
  });

  test("an error state shows its detail in the status line", async ({
    page,
  }) => {
    await openPanel(page, {
      agent_state: {
        state: "error",
        badge: 0,
        detail: "BrowserOS not reachable",
      },
    });
    await expect(page.getByTestId("agent-status")).toContainText(
      "BrowserOS not reachable",
    );
  });

  test("the icon's open-panel event switches the main window to the agent tab", async ({
    page,
  }) => {
    await mockTauri(page, { agent_state: IDLE });
    await page.goto("/");
    await expect(page.getByTestId("route-agent")).toHaveCount(0);
    await expect
      .poll(async () =>
        (await calls(page, "plugin:event|listen")).map((c) => c.args.event),
      )
      .toContain("agent-open-panel");
    await emit(page, "agent-open-panel", null);
    await expect(page.getByTestId("route-agent")).toBeVisible();
  });
});

test.describe("shortcuts editor", () => {
  const CLUB = {
    name: "club",
    steps: 'Open https://club.example.com, click "Log in"',
  };

  test("saves a new shortcut and deletes one", async ({ page }) => {
    await openPanel(page, {
      agent_shortcuts_list: [CLUB],
      agent_shortcut_save: null,
      agent_shortcut_delete: null,
    });
    await page.getByRole("tab", { name: "Shortcuts" }).click();
    await expect(page.getByText("club", { exact: true })).toBeVisible();

    await page.getByRole("button", { name: "New shortcut" }).click();
    const save = page.getByRole("button", { name: "Save shortcut" });
    await expect(save).toBeDisabled();
    await page.getByRole("textbox", { name: "Name" }).fill("fernbox");
    await page
      .getByRole("textbox", { name: "Steps" })
      .fill("Open fernbox app and sign in");
    await respond(page, "agent_shortcuts_list", [
      CLUB,
      { name: "fernbox", steps: "Open fernbox app and sign in" },
    ]);
    await save.click();
    expect(
      (await calls(page, "agent_shortcut_save")).map((c) => c.args),
    ).toEqual([{ name: "fernbox", steps: "Open fernbox app and sign in" }]);
    await expect(page.getByText("fernbox", { exact: true })).toBeVisible();

    await respond(page, "agent_shortcuts_list", [
      { name: "fernbox", steps: "Open fernbox app and sign in" },
    ]);
    await page.getByRole("button", { name: "Delete club" }).click();
    await page.getByRole("button", { name: "Delete", exact: true }).click();
    expect(
      (await calls(page, "agent_shortcut_delete")).map((c) => c.args),
    ).toEqual([{ name: "club" }]);
    await expect(page.getByText("club", { exact: true })).toHaveCount(0);
  });

  test("a duplicate name is refused before saving", async ({ page }) => {
    await openPanel(page, { agent_shortcuts_list: [CLUB] });
    await page.getByRole("tab", { name: "Shortcuts" }).click();
    await page.getByRole("button", { name: "New shortcut" }).click();
    await page.getByRole("textbox", { name: "Name" }).fill("Club");
    await page.getByRole("textbox", { name: "Steps" }).fill("x");
    await expect(
      page.getByText("You already have a shortcut called"),
    ).toBeVisible();
    await expect(
      page.getByRole("button", { name: "Save shortcut" }),
    ).toBeDisabled();
  });

  test("edits an existing shortcut's steps", async ({ page }) => {
    await openPanel(page, {
      agent_shortcuts_list: [CLUB],
      agent_shortcut_save: null,
    });
    await page.getByRole("tab", { name: "Shortcuts" }).click();
    await page.getByRole("button", { name: "Edit club" }).click();
    const steps = page.getByRole("textbox", { name: "Steps" });
    await steps.fill("Open the club page and sign in");
    await page.getByRole("button", { name: "Save shortcut" }).click();
    expect(
      (await calls(page, "agent_shortcut_save")).map((c) => c.args),
    ).toEqual([{ name: "club", steps: "Open the club page and sign in" }]);
  });
});

test.describe("failed reads", () => {
  test("a failed state read shows the agent can't be reached, not that work mode is off", async ({ page }) => {
    await mockTauri(page, { agent_state: UNREACHABLE }, "agent-icon");
    await page.goto(ICON);
    await expect(icon(page)).toHaveAccessibleName("Agent, can't be reached");
  });

  test("the panel says it can't reach the agent", async ({ page }) => {
    await openPanel(page, { agent_state: UNREACHABLE });
    const status = page.getByTestId("agent-status");
    await expect(status).toContainText("Can't reach the agent");
    await expect(status).not.toContainText("Work mode is off");
  });

  test("a list that fails to load says so and retries", async ({ page }) => {
    await openPanel(page, { agent_requests_list: { __error: "database is locked" } });
    const alert = page.getByRole("alert").filter({ hasText: "database is locked" });
    await expect(alert).toContainText("Couldn't load the requests");
    await expect(page.getByText("Nothing here yet.")).toHaveCount(0);
    await respond(page, "agent_requests_list", [REQUESTS[0]]);
    await alert.getByRole("button", { name: "Try again" }).click();
    await expect(await ask(page, "toolu_01")).toBeVisible();
  });

  test("shortcuts that fail to load say so and retry", async ({ page }) => {
    await openPanel(page, { agent_shortcuts_list: { __error: "database is locked" } });
    await page.getByRole("tab", { name: "Shortcuts" }).click();
    const alert = page.getByRole("alert").filter({ hasText: "database is locked" });
    await expect(alert).toContainText("Couldn't load your shortcuts");
    await respond(page, "agent_shortcuts_list", [{ name: "club", steps: "Open the club page" }]);
    await alert.getByRole("button", { name: "Try again" }).click();
    await expect(page.getByText("club", { exact: true })).toBeVisible();
  });
});

test.describe("verification round 1", () => {
  test("a long summary must be read in full before Allow (vf-63)", async ({ page }) => {
    await openPanel(page, { agent_requests_list: [REQUESTS[1]] });
    const row = await ask(page, "toolu_02");
    await expect(row.getByRole("button", { name: "Allow" })).toBeDisabled();
    await expect(row).toContainText("Read the whole action first");
    await row.getByRole("button", { name: "Show all" }).click();
    await expect(row.getByRole("button", { name: "Allow" })).toBeEnabled();
  });

  test("direction controls in a summary are removed and flagged (vf-62)", async ({ page }) => {
    await openPanel(page, {
      agent_requests_list: [{ ...REQUESTS[0], id: "toolu_09", summary: "Send to bob\u202Emoc.evil\u202C" }],
    });
    const row = await ask(page, "toolu_09");
    const summary = row.locator(".agent-request__summary");
    await expect(summary).toHaveAttribute("dir", "ltr");
    expect(await summary.textContent()).toBe("Send to bobmoc.evil");
    await expect(row).toContainText("Hidden characters were removed");
  });

  test("unreachable has a Try again that reads the state again (vf-64)", async ({ page }) => {
    await openPanel(page, { agent_state: UNREACHABLE });
    const status = page.getByTestId("agent-status");
    await expect(status).toContainText("Can't reach the agent");
    await respond(page, "agent_state", IDLE);
    await page.getByRole("button", { name: "Try again" }).click();
    await expect(status).toContainText("Ready for a job");
  });

  test("activity and schedule that fail to load say so (vf-66)", async ({ page }) => {
    await openPanel(page, {
      agent_log: { __error: "log unavailable" },
      agent_jobs_list: { __error: "jobs unavailable" },
    });
    await openActivity(page);
    await expect(page.getByRole("alert").filter({ hasText: "log unavailable" })).toContainText("Couldn't load the activity");
    await page.getByRole("tab", { name: "Scheduled" }).click();
    await expect(page.getByRole("alert").filter({ hasText: "jobs unavailable" })).toContainText("Couldn't load the schedule");
  });
});

test.describe("in the core's 420x600 agent-icon window (vf-61)", () => {
  test.use({ viewport: { width: 420, height: 600 } });

  const inside = async (page: Page) =>
    page.evaluate(() =>
      Array.from(document.querySelectorAll<HTMLElement>("button, .agent-quick")).every((el) => {
        const r = el.getBoundingClientRect();
        return r.left >= 0 && r.top >= 0 && r.right <= window.innerWidth && r.bottom <= window.innerHeight;
      }),
    );

  test("the icon, the quick select and a failure line fit, and each is reported as clickable", async ({ page }) => {
    await mockTauri(page, { agent_state: IDLE, agent_dashboard_get: { __error: "no dashboard" } }, "agent-icon");
    await page.goto(ICON);
    await expect(icon(page)).toBeVisible();
    expect(await inside(page)).toBe(true);
    await icon(page).click();
    await page.waitForTimeout(700); // let it unfold
    expect(await inside(page)).toBe(true);
    await expect.poll(() => reportedRects(page)).toBeGreaterThan(5);
    await quick(page).getByRole("button", { name: "Start a timer" }).click();
    await page.waitForTimeout(700);
    expect(await inside(page)).toBe(true);
    await quick(page).getByRole("button", { name: "Back" }).click();
    await quick(page).getByRole("button", { name: "New note" }).click();
    await expect(quick(page).getByRole("alert")).toContainText("That didn't work");
    expect(await inside(page)).toBe(true);
    await page.keyboard.press("Escape");
    await expect.poll(() => reportedRects(page)).toBe(1);
  });
});

test.describe("approval detail (ruling: an approval never hides what it approves)", () => {
  // A 2 kB action input with a planted direction override in the middle.
  const DETAIL =
    '{"selector":"#reply","text":"' + "Thanks, see you Friday. ".repeat(85) + "\u202Eevil\u202C" + "End of the reply.\"}";

  test("Show all renders the full detail, and Allow waits until it has been shown", async ({ page }) => {
    await openPanel(page, {
      agent_requests_list: [{ ...REQUESTS[0], id: "toolu_20", summary: "Type a reply into #reply", detail: DETAIL }],
    });
    const row = await ask(page, "toolu_20");
    const allow = row.getByRole("button", { name: "Allow" });
    await expect(allow).toBeDisabled();
    await expect(row.locator(".agent-request__detail")).toHaveCount(0);
    await row.getByRole("button", { name: "Show all" }).click();
    const detail = row.locator(".agent-request__detail");
    await expect(detail).toHaveAttribute("dir", "ltr");
    await expect(detail).toContainText("End of the reply.");
    expect(await detail.textContent()).not.toContain("\u202E");
    await expect(row).toContainText("Hidden characters were removed");
    expect(await detail.evaluate((el) => el.scrollHeight > el.clientHeight)).toBe(true);
    await expect(allow).toBeEnabled();
    await row.getByRole("button", { name: "Show less" }).click();
    await expect(allow).toBeEnabled(); // it has been shown
  });

  test("without detail a short summary keeps today's behaviour", async ({ page }) => {
    await openPanel(page, { agent_requests_list: [REQUESTS[0]] });
    const row = await ask(page, "toolu_01");
    await expect(row.getByRole("button", { name: "Show all" })).toHaveCount(0);
    await expect(row.getByRole("button", { name: "Allow" })).toBeEnabled();
  });
});

test.describe("verification round 2", () => {
  test("a long summary with a detail: Show all opens both, then Allow (vf-94)", async ({ page }) => {
    await openPanel(page, {
      agent_requests_list: [{ ...REQUESTS[1], id: "toolu_30", detail: '{"text":"the whole reply"}' }],
    });
    const row = await ask(page, "toolu_30");
    await expect(row.getByRole("button", { name: "Allow" })).toBeDisabled();
    await expect(row.locator(".agent-request__summary")).toHaveAttribute("data-clamped", "true");
    await row.getByRole("button", { name: "Show all" }).click();
    await expect(row.locator(".agent-request__detail")).toContainText("the whole reply");
    await expect(row.locator(".agent-request__summary")).not.toHaveAttribute("data-clamped", /.*/);
    await expect(row.getByRole("button", { name: "Allow" })).toBeEnabled();
  });

  test("rects are sent again when the window is shown (vf-80)", async ({ page }) => {
    await mockTauri(page, { agent_state: IDLE }, "agent-icon");
    await page.goto(ICON);
    await expect.poll(() => reportedRects(page)).toBe(1);
    const sent = async () =>
      (await calls(page, "plugin:event|emit")).filter((c) => c.args.event === "agent-icon-rects").length;
    const before = await sent();
    // The core shows a hidden window: the page becomes visible again (vf-106: focus never fires,
    // the window isn't focusable, so only visibility is listened to).
    await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
    await expect.poll(sent).toBeGreaterThan(before);
  });
});

test("the icon tells the core when the wheel opens and closes, so it can take focus (vf-83)", async ({ page }) => {
  await mockTauri(page, { agent_state: IDLE }, "agent-icon");
  await page.goto(ICON);
  const wheel = async () =>
    (await calls(page, "plugin:event|emit")).filter((c) => c.args.event === "agent-icon-wheel").map((c) => c.args.payload);
  await icon(page).click();
  await expect.poll(wheel).toEqual([{ open: true }]);
  await page.keyboard.press("Escape");
  await expect.poll(wheel).toEqual([{ open: true }, { open: false }]);
});

test("the wheel closes when the window loses focus, telling the core (vf-104)", async ({ page }) => {
  await mockTauri(page, { agent_state: IDLE }, "agent-icon");
  await page.goto(ICON);
  const wheel = async () =>
    (await calls(page, "plugin:event|emit")).filter((c) => c.args.event === "agent-icon-wheel").map((c) => c.args.payload);
  await icon(page).click();
  await expect(quick(page)).toBeVisible();
  await page.evaluate(() => window.dispatchEvent(new Event("blur")));
  await expect(quick(page)).toHaveCount(0);
  await expect.poll(wheel).toEqual([{ open: true }, { open: false }]);
});

test.describe("t6-26: the agent page at the app's default 720x600 window", () => {
  test.use({ viewport: { width: 720, height: 600 } });

  // Every scrolled pixel on the page, so a test can say "without scrolling".
  const scrolled = (page: Page) =>
    page.evaluate(() => window.scrollY + [...document.querySelectorAll("*")].reduce((n, el) => n + el.scrollTop, 0));

  test("a long request's Allow and Deny are visible without scrolling (G8)", async ({ page }) => {
    await openPanel(page, {
      agent_requests_list: [
        { ...REQUESTS[1], id: "toolu_40", detail: `{"text":"${"the whole reply ".repeat(200)}"}` },
        REQUESTS[0],
      ],
    });
    const row = await ask(page, "toolu_40");
    const allow = row.getByRole("button", { name: "Allow" });
    const deny = row.getByRole("button", { name: "Deny" });
    await expect(deny).toBeInViewport({ ratio: 1 });
    await expect(allow).toBeInViewport({ ratio: 1 });
    const showAll = row.getByRole("button", { name: "Show all" });
    await expect(showAll).toBeInViewport({ ratio: 1 });
    // t6-31: a waiting job opens scrolled to its ask; Show all itself must not scroll the page.
    const before = await scrolled(page);
    await showAll.click();
    await expect(allow).toBeEnabled();
    expect(await scrolled(page)).toBe(before);
    await expect(allow).toBeInViewport({ ratio: 1 });
    await expect(deny).toBeInViewport({ ratio: 1 });
  });

  test("activity says what the agent did in plain words, routine steps behind a toggle (G6)", async ({ page }) => {
    const at = new Date().toISOString();
    await openPanel(page, {
      agent_log: [
        { id: 5, job: "job-1", at, text: "Saved 5 flashcards to your notes." },
        { id: 4, job: "job-1", at, text: "can_use_tool mcp__whisper__write_note toolu_01Wn: allow" },
        { id: 3, job: "job-1", at, text: "can_use_tool mcp__browseros__click toolu_01Ck: deny" },
        { id: 2, job: "job-1", at, text: "can_use_tool mcp__whisper__add_block toolu_01Ab: allow" },
        { id: 1, job: "job-1", at, text: "can_use_tool mcp__whisper__create_tab toolu_01Ct: allow" },
      ],
    });
    await openActivity(page);
    const panel = page.getByRole("tabpanel");
    await expect(panel.getByText("Saved a note")).toBeVisible();
    await expect(panel.getByText("Not allowed to click on a page")).toBeVisible();
    await expect(panel.getByText("Saved 5 flashcards to your notes.")).toBeVisible();
    await expect(panel.getByText("Added a block")).toHaveCount(0);
    await expect(panel.getByText("2 routine steps hidden")).toBeVisible();
    await expect(panel).not.toContainText("toolu_");
    await expect(panel).not.toContainText("can_use_tool");

    const toggle = panel.getByRole("button", { name: "Show every step" });
    await expect(toggle).toHaveAttribute("aria-pressed", "false");
    await toggle.click();
    await expect(toggle).toHaveAttribute("aria-pressed", "true");
    await expect(panel.getByText("Added a block")).toBeVisible();
    await expect(panel.getByText("Opened a tab")).toBeVisible();
    await expect(panel.getByText("2 routine steps hidden")).toHaveCount(0);
    await expect(panel).not.toContainText("toolu_");
    await toggle.click();
    await expect(panel.getByText("Added a block")).toHaveCount(0);
  });
});

test.describe("t6-26 follow-up: plain words everywhere (G10, request chip)", () => {
  test("a request names its action in words, not the tool's mcp__ name", async ({ page }) => {
    await openPanel(page, {
      agent_requests_list: [{ ...REQUESTS[0], id: "toolu_50", tool: "mcp__browseros__fill", summary: "Type hello into #reply" }],
    });
    const row = await ask(page, "toolu_50");
    await expect(row.locator(".agent-chip")).toHaveText("Fill in a form field");
    await expect(row).not.toContainText("mcp__");
  });

  test("activity shows markdown as plain text and never renders HTML from a line", async ({ page }) => {
    const at = new Date().toISOString();
    await openPanel(page, {
      agent_log: [
        { id: 2, job: "job-1", at, text: "## History revision\n**Saved** 5 bullets to `Notes`:\n- debt from wars" },
        { id: 1, job: "job-1", at, text: 'Read <img src="x" onerror="window.__xss=1"> a <b>page</b>' },
      ],
    });
    await openActivity(page);
    const panel = page.getByRole("tabpanel");
    await expect(panel.getByText("Saved 5 bullets to Notes:")).toBeVisible();
    await expect(panel.getByText("• debt from wars")).toBeVisible();
    await expect(panel).not.toContainText("**");
    await expect(panel).not.toContainText("##");
    await expect(panel.locator("img, b")).toHaveCount(0);
    expect(await page.evaluate(() => (window as unknown as { __xss?: number }).__xss)).toBeUndefined();
  });
});

test.describe("t6-26 G12: an element approval says what it acts on, at 720x600", () => {
  test.use({ viewport: { width: 720, height: 600 } });
  const GMAIL = { title: "Gmail – Inbox", url: "https://mail.google.com/mail/u/0/#inbox" };
  const click = (id: string, extra: Record<string, unknown>) => ({
    ...REQUESTS[0],
    id,
    tool: "mcp__browseros__click",
    summary: "Click e264",
    ...extra,
  });

  test("a risky Send is a plain sentence, marked red with a warning, and Allow is not pre-focused", async ({ page }) => {
    await openPanel(page, {
      agent_requests_list: [
        click("toolu_60", { element: { role: "button", name: "Send", label: null }, element_unknown: false, page: GMAIL, risky: true }),
      ],
    });
    const row = await ask(page, "toolu_60");
    await expect(row.locator(".agent-target")).toHaveText("Click ‘Send’ (button) on mail.google.com (Gmail – Inbox)");
    const el = row.locator(".agent-target__element");
    await expect(el).toHaveAttribute("data-risky", "true");
    await expect(el.locator("svg")).toHaveCount(1);
    await expect(row.getByText("Risky action")).toBeVisible();
    const allow = row.getByRole("button", { name: "Allow" });
    await expect(allow).toBeInViewport({ ratio: 1 });
    await expect(row.getByRole("button", { name: "Deny" })).toBeInViewport({ ratio: 1 });
    await expect(allow).not.toBeFocused();
    expect(await page.evaluate(() => document.activeElement?.textContent ?? "")).not.toBe("Allow");
  });

  test("a safe button reads the same way, without the risky marks", async ({ page }) => {
    await openPanel(page, {
      agent_requests_list: [click("toolu_61", { element: { role: "button", name: "Save & close" }, page: GMAIL, risky: false })],
    });
    const row = await ask(page, "toolu_61");
    await expect(row.locator(".agent-target")).toHaveText(
      "Click ‘Save & close’ (button) on mail.google.com (Gmail – Inbox)",
    );
    await expect(row.locator(".agent-target__element")).not.toHaveAttribute("data-risky", /.*/);
    await expect(row.getByText("Risky action")).toHaveCount(0);
  });

  test("an element Tellwright couldn't identify is shown risky and says to check the page", async ({ page }) => {
    // The chief of staff's G12 ruling: unknown could be Send or Delete, so it is red like the sidecar's fail-safe.
    await openPanel(page, {
      agent_requests_list: [click("toolu_62", { element: null, element_unknown: true, page: GMAIL, risky: true })],
    });
    const row = await ask(page, "toolu_62");
    await expect(row.locator(".agent-target")).toHaveText(
      "Click an element Tellwright couldn’t identify on mail.google.com (Gmail – Inbox)",
    );
    await expect(row.getByText("Check the page to see what this is before you allow it.")).toBeVisible();
    await expect(row.getByText("Risky action")).toBeVisible();
    const el = row.locator(".agent-target__element");
    await expect(el).toHaveAttribute("data-risky", "true");
    await expect(el.locator("svg")).toHaveCount(1);
    await expect(row.getByRole("button", { name: "Allow" })).not.toBeFocused();
  });

  test("an act request reads its verb from the action's kind", async ({ page }) => {
    await openPanel(page, {
      agent_requests_list: [
        click("toolu_64", {
          tool: "mcp__browseros__act",
          summary: 'Risky, this could send, pay or delete: act button "Send" on mail.google.com: {"kind":"click","ref":"e264"}',
          detail: '{"kind":"click","ref":"e264"}',
          element: { role: "button", name: "Send", label: null },
          element_unknown: false,
          page: GMAIL,
          risky: true,
        }),
      ],
    });
    const row = await ask(page, "toolu_64");
    await expect(row.locator(".agent-target")).toHaveText("Click \u2018Send\u2019 (button) on mail.google.com (Gmail \u2013 Inbox)");
    await expect(row.locator(".agent-target__element")).toHaveAttribute("data-risky", "true");
  });

  test("a page-made name is shown as text, never as markup", async ({ page }) => {
    await openPanel(page, {
      agent_requests_list: [click("toolu_63", { element: { role: "button", name: "<b>Send</b>" }, page: GMAIL })],
    });
    const row = await ask(page, "toolu_63");
    await expect(row.locator(".agent-target")).toContainText("‘<b>Send</b>’ (button)");
    await expect(row.locator(".agent-target b")).toHaveCount(0);
  });
});

test.describe("t6-27: delete a repeating job, and script approvals, at 720x600", () => {
  test.use({ viewport: { width: 720, height: 600 } });
  const GMAIL = { title: "Gmail – Inbox", url: "https://mail.google.com/mail/u/0/#inbox" };
  const JOBS = {
    schedules: [
      { id: 7, text: "Stretch break", every: "30m", next_run: new Date(Date.now() + 600_000).toISOString() },
      { id: 8, text: "Check my timetable", every: "1d", next_run: new Date(Date.now() + 3_600_000).toISOString() },
    ],
    jobs: [],
    spent_usd: 0,
  };

  test("G13: Delete asks first; Keep it leaves the job, Stop it removes it as the user's own action", async ({ page }) => {
    await openPanel(page, { agent_jobs_list: JOBS, agent_schedule_cancel: null });
    await page.getByRole("tab", { name: "Scheduled" }).click();
    const panel = page.getByRole("tabpanel");
    await panel.getByRole("button", { name: "Delete “Stretch break”" }).click();
    await expect(panel.getByText("Stop this repeating job?")).toBeVisible();
    const keep = panel.getByRole("button", { name: "Keep it" });
    await expect(keep).toBeFocused();
    await keep.click();
    await expect(panel.getByText("Stop this repeating job?")).toHaveCount(0);
    expect(await calls(page, "agent_schedule_cancel")).toHaveLength(0);

    await panel.getByRole("button", { name: "Delete “Stretch break”" }).click();
    await page.keyboard.press("Escape");
    await expect(panel.getByText("Stop this repeating job?")).toHaveCount(0);

    const loadsBefore = (await calls(page, "agent_jobs_list")).length;
    await panel.getByRole("button", { name: "Delete “Stretch break”" }).click();
    await panel.getByRole("button", { name: "Stop it" }).click();
    await expect(panel.getByText("Stretch break")).toHaveCount(0);
    await expect(panel.getByText("Check my timetable")).toBeVisible();
    expect((await calls(page, "agent_schedule_cancel")).map((c) => c.args)).toEqual([{ id: 7 }]);
    expect(await calls(page, "agent_request_decide")).toHaveLength(0);
    await expect.poll(async () => (await calls(page, "agent_jobs_list")).length).toBeGreaterThan(loadsBefore);
  });

  test("G13: a delete that fails says so and keeps the job", async ({ page }) => {
    await openPanel(page, { agent_jobs_list: JOBS, agent_schedule_cancel: { __error: "no such schedule" } });
    await page.getByRole("tab", { name: "Scheduled" }).click();
    const panel = page.getByRole("tabpanel");
    await panel.getByRole("button", { name: "Delete “Stretch break”" }).click();
    await panel.getByRole("button", { name: "Stop it" }).click();
    await expect(panel.getByRole("alert")).toHaveText("Couldn’t stop it: no such schedule");
    await expect(panel.getByText("Stretch break")).toBeVisible();
  });

  test("G15: a page script reads Run a script on this page, marked risky once, with its code shown as text", async ({ page }) => {
    const code = "document.querySelector('#send').click(); // <img src=x onerror=\"window.__xss=1\">";
    await openPanel(page, {
      agent_requests_list: [
        {
          ...REQUESTS[0],
          id: "toolu_70",
          tool: "mcp__browseros__evaluate_script",
          summary: "Risky, this could send, pay or delete: evaluate_script on mail.google.com",
          detail: JSON.stringify({ page: 1, expression: code }),
          action: "script",
          code,
          element: null,
          element_unknown: false,
          page: GMAIL,
          risky: true,
        },
      ],
    });
    const row = await ask(page, "toolu_70");
    await expect(row.locator(".agent-target")).toHaveText("Run a script on this page: mail.google.com (Gmail – Inbox)");
    // Design pass 3 (CoS ruling): the "Risky action" tag is the card's one red mark.
    await expect(row.getByText("Risky action")).toHaveCount(1);
    await expect(row.locator("[data-risky='true']")).toHaveCount(0);
    await expect(row).not.toContainText("couldn’t identify");
    const block = row.locator("pre.agent-script");
    await expect(block).toHaveText(code);
    await expect(block).toHaveAttribute("dir", "ltr");
    await expect(row.locator("img")).toHaveCount(0);
    expect(await page.evaluate(() => (window as unknown as { __xss?: number }).__xss)).toBeUndefined();
    await expect(row.getByRole("button", { name: "Deny" })).toBeInViewport({ ratio: 1 });
    await expect(row.getByRole("button", { name: "Allow" })).toBeInViewport({ ratio: 1 });
    await expect(row.getByRole("button", { name: "Allow" })).not.toBeFocused();
  });
});

test.describe("t6-30: scheduled jobs with work mode off (decision 66), at 720x600", () => {
  test.use({ viewport: { width: 720, height: 600 } });
  const at7 = () => {
    const d = new Date();
    d.setHours(7, 0, 0, 0);
    return d.toISOString();
  };
  const SCHEDULE = { id: 7, text: "Stretch break", every: "30m", next_run: new Date(Date.now() + 600_000).toISOString() };

  test("the wake setting reads and saves, and the schedule line follows it", async ({ page }) => {
    await openPanel(page, {
      agent_jobs_list: { schedules: [SCHEDULE], jobs: [], spent_usd: 0 },
      agent_wake_get: true,
      agent_wake_set: null,
    });
    await page.getByRole("tab", { name: "Scheduled" }).click();
    const panel = page.getByRole("tabpanel");
    const sw = panel.getByRole("switch", { name: "Run scheduled jobs when work mode is off" });
    await expect(sw).toHaveAttribute("aria-checked", "true");
    await expect(
      panel.getByText(
        "Runs while Tellwright is open (even with work mode off). If Tellwright is closed or the PC is asleep, you’ll get a notice to run it.",
      ),
    ).toBeVisible();
    await sw.click();
    await expect(sw).toHaveAttribute("aria-checked", "false");
    expect((await calls(page, "agent_wake_set")).map((c) => c.args)).toEqual([{ on: false }]);
    await expect(
      panel.getByText("Runs only while work mode is on. If it’s off, Tellwright is closed or the PC is asleep, you’ll get a notice to run it."),
    ).toBeVisible();
  });

  test("a wake setting that can't be saved goes back and says so", async ({ page }) => {
    await openPanel(page, {
      agent_jobs_list: { schedules: [SCHEDULE], jobs: [], spent_usd: 0 },
      agent_wake_get: true,
      agent_wake_set: { __error: "store locked" },
    });
    await page.getByRole("tab", { name: "Scheduled" }).click();
    const panel = page.getByRole("tabpanel");
    const sw = panel.getByRole("switch", { name: "Run scheduled jobs when work mode is off" });
    await sw.click();
    await expect(panel.getByRole("alert")).toHaveText("Couldn’t save that: store locked");
    await expect(sw).toHaveAttribute("aria-checked", "true");
  });

  test("a missed job shows once, on any tab, with Run now and Skip", async ({ page }) => {
    await openPanel(page, {
      agent_jobs_list: {
        schedules: [SCHEDULE],
        jobs: [],
        spent_usd: 0,
        missed: [
          { schedule_id: 7, text: "Stretch break", due_at: new Date(Date.parse(at7()) - 3_600_000).toISOString() },
          { schedule_id: 7, text: "Stretch break", due_at: at7() },
          { schedule_id: 8, text: "Check my timetable", due_at: at7() },
        ],
      },
      agent_wake_get: true,
      agent_missed_run: null,
      agent_missed_skip: null,
    });
    const notices = page.getByRole("region", { name: "Missed scheduled jobs" });
    // Design pass (6): the line names no cause it can't know.
    await expect(notices.getByText("Didn’t run at 7:00 AM: Stretch break")).toBeVisible();
    await expect(notices.getByText(/: Stretch break$/)).toHaveCount(1);
    await expect(page.getByRole("tab", { name: /Jobs/ })).toHaveAttribute("aria-selected", "true");

    const loadsBefore = (await calls(page, "agent_jobs_list")).length;
    await notices.getByRole("button", { name: "Run now: Stretch break" }).click();
    await expect(notices.getByText(/Stretch break/)).toHaveCount(0);
    expect((await calls(page, "agent_missed_run")).map((c) => c.args)).toEqual([{ scheduleId: 7 }]);
    await expect.poll(async () => (await calls(page, "agent_jobs_list")).length).toBeGreaterThan(loadsBefore);

    await notices.getByRole("button", { name: "Skip: Check my timetable" }).click();
    await expect(page.getByRole("region", { name: "Missed scheduled jobs" })).toHaveCount(0);
    expect((await calls(page, "agent_missed_skip")).map((c) => c.args)).toEqual([{ scheduleId: 8 }]);
  });

  test("with the setting unknown, the schedule line makes no promise (vc-t6-30fe-L1)", async ({ page }) => {
    await openPanel(page, { agent_jobs_list: { schedules: [SCHEDULE], jobs: [], spent_usd: 0 }, agent_wake_get: { __error: "no core" } });
    await page.getByRole("tab", { name: "Scheduled" }).click();
    const panel = page.getByRole("tabpanel");
    await expect(panel.getByRole("switch")).toHaveCount(0);
    await expect(
      panel.getByText("Runs only while work mode is on. If it’s off, Tellwright is closed or the PC is asleep, you’ll get a notice to run it."),
    ).toBeVisible();
  });

  test("a schedule approval says when the job will run", async ({ page }) => {
    await openPanel(page, {
      agent_wake_get: true,
      agent_requests_list: [
        { ...REQUESTS[0], id: "toolu_80", tool: "mcp__whisper__schedule_job", summary: 'Schedule "Stretch break" every 30m' },
      ],
    });
    await expect(
      (await ask(page, "toolu_80"))
        .getByText(
          "Runs while Tellwright is open (even with work mode off). If Tellwright is closed or the PC is asleep, you’ll get a notice to run it.",
        ),
    ).toBeVisible();
    await expect(page.getByTestId("request-toolu_80").getByRole("button", { name: "Allow" })).toBeEnabled();
  });
});

test.describe("t6-32 (decision 71): autonomy, Stop all and the daily cap, at 720x600", () => {
  test.use({ viewport: { width: 720, height: 600 } });
  const BUSY = { state: "busy", badge: 0 };
  const JOBS = (today: number, cap: number) => ({ schedules: [], jobs: [], spent_usd: 4.38, missed: [], spent_today_usd: today, spend_cap_usd: cap });

  test("activity words what the agent did on its own, with no JSON", async ({ page }) => {
    const at = new Date().toISOString();
    await openPanel(page, {
      agent_log: [
        { id: 4, job: "job-1", at, text: 'auto (reversible_typing): fill {"page":1,"element":7,"text":"my secret draft"}' },
        { id: 3, job: "job-1", at, text: "can_use_tool mcp__browseros__fill toolu_01Fl: allow (auto: reversible_typing)" },
        { id: 2, job: "job-1", at, text: 'auto (read_only_script): evaluate_script {"page":1,"expression":"document.title"}' },
        { id: 1, job: "job-1", at, text: 'auto (opening_page): navigate_page {"url":"https://www.example.com/a"}' },
      ],
    });
    await openActivity(page);
    const panel = page.getByRole("tabpanel");
    await expect(panel.getByText("Filled in a form field (on its own)")).toBeVisible();
    await expect(panel.getByText("Opened a web page (on its own)")).toBeVisible();
    // Decision 79: a script that ran on its own is never routine.
    await expect(panel.getByText("Ran a script on a page (on its own)")).toBeVisible();
    await expect(panel).not.toContainText("{");
    await expect(panel).not.toContainText("auto (");
    await expect(panel).not.toContainText("secret");
    await panel.getByRole("button", { name: "Show every step" }).click();
    await expect(panel.getByText(/^Filled in a form field/)).toHaveCount(2);
  });

  test("Stop all is a brake: one press stops everything and says how many (vc-t6-32fe-L1)", async ({ page }) => {
    await openPanel(page, { agent_state: BUSY, agent_jobs_list: JOBS(1.2, 5), agent_stop_all: 2 });
    const stop = page.getByRole("button", { name: "Stop all" });
    await expect(stop).toBeInViewport();
    await expect(stop).toHaveAccessibleDescription("Stops every running and queued job and denies what’s waiting.");
    await stop.click();
    await expect(page.getByRole("status").filter({ hasText: "Stopped" })).toHaveText("Stopped: 2 jobs and requests ended.");
    expect(await calls(page, "agent_stop_all")).toHaveLength(1);
    // No confirm step: nothing stands between the press and the stop.
    await expect(page.getByRole("button", { name: "Keep going" })).toHaveCount(0);
  });

  test("Stop all works from the keyboard with one key", async ({ page }) => {
    await openPanel(page, { agent_state: BUSY, agent_jobs_list: JOBS(1.2, 5), agent_stop_all: 1 });
    await page.getByRole("button", { name: "Stop all" }).focus();
    await page.keyboard.press("Enter");
    await expect(page.getByRole("status").filter({ hasText: "Stopped" })).toHaveText("Stopped: 1 job or request ended.");
    expect(await calls(page, "agent_stop_all")).toHaveLength(1);
  });

  test("Stop all with nothing running says so; it isn't shown while the agent is idle", async ({ page }) => {
    await openPanel(page, { agent_state: BUSY, agent_jobs_list: JOBS(0, 5), agent_stop_all: 0 });
    await page.getByRole("button", { name: "Stop all" }).click();
    await expect(page.getByText("Nothing was running.")).toBeVisible();
  });

  test("an idle agent shows no Stop all", async ({ page }) => {
    await openPanel(page, { agent_jobs_list: JOBS(0, 5) });
    await expect(page.getByRole("button", { name: "Stop all" })).toHaveCount(0);
  });

  test("today's spend against the cap, and the cap can be changed", async ({ page }) => {
    await openPanel(page, { agent_jobs_list: JOBS(1.2, 5), agent_spend_cap_set: null });
    await expect(page.getByTestId("agent-spend")).toContainText("Today $1.20 of $5.00 · Total $4.38 of $50.00");
    await page.getByRole("button", { name: "Change cap" }).click();
    const input = page.getByRole("spinbutton", { name: "Daily cap in US dollars" });
    await expect(input).toBeFocused();
    await expect(input).toHaveValue("5");
    await input.fill("10");
    await page.getByRole("button", { name: "Save cap" }).click();
    expect((await calls(page, "agent_spend_cap_set")).map((c) => c.args)).toEqual([{ usd: 10 }]);
    await expect(input).toHaveCount(0);
  });

  test("a cap the core refuses says why and stays open", async ({ page }) => {
    await openPanel(page, {
      agent_jobs_list: JOBS(1.2, 5),
      agent_spend_cap_set: { __error: "The daily agent spending cap can be from $0.50 to $50." },
    });
    await page.getByRole("button", { name: "Change cap" }).click();
    await page.getByRole("spinbutton", { name: "Daily cap in US dollars" }).fill("60");
    await page.getByRole("button", { name: "Save cap" }).click();
    await expect(page.getByRole("alert")).toHaveText("The daily agent spending cap can be from $0.50 to $50.");
    await expect(page.getByRole("spinbutton", { name: "Daily cap in US dollars" })).toBeVisible();
  });

  test("at the cap, the line says new jobs wait for midnight", async ({ page }) => {
    await openPanel(page, { agent_jobs_list: JOBS(5, 5) });
    await expect(page.getByText("Today’s cap is reached ($5.00). New jobs wait until midnight, or raise the cap.")).toBeVisible();
  });

  test("each ask says why it asks", async ({ page }) => {
    await openPanel(page, {
      agent_requests_list: [{ ...REQUESTS[0], id: "toolu_90", rule: "sends_to_people" }],
    });
    await expect((await ask(page, "toolu_90")).getByText("Asks because it sends something to other people.")).toBeVisible();
    await expect(page.getByTestId("request-toolu_90")).not.toContainText("sends_to_people");
  });
});

test.describe("t6-31 (decision 70): the Jobs list and each job's timeline, at 720x600", () => {
  test.use({ viewport: { width: 720, height: 600 } });
  const T = (min: number) => new Date(Date.parse("2026-12-01T09:00:00Z") + min * 60_000).toISOString();
  const base = { due_at: null, late: false, seen: true, input_tokens: 0, output_tokens: 0, started_at: null, ended_at: null };
  const JOB_DONE = {
    ...base,
    id: "J2",
    text: "Make flashcards from my recipe notes on sourdough",
    status: "done",
    created_at: T(10),
    started_at: T(10),
    ended_at: new Date(Date.parse(T(10)) + 91_000).toISOString(),
    cost_usd: 0.08,
    headline: "Made 12 sourdough flashcards in a new Recipes tab.",
    source: "voice",
    models: ["claude-haiku-5-5", "claude-sonnet-5-5"],
    input_tokens: 36_000,
    output_tokens: 7_100,
    seen: false,
  };
  const JOBS = [
    { ...base, id: "J1", text: "Find the last three garden club newsletters", status: "running", created_at: T(40), cost_usd: 0.001, source: "typed", models: ["claude-haiku-5-5"] },
    JOB_DONE,
    { ...base, id: "J3", text: "Download this week's timetable", status: "error", created_at: T(-60), cost_usd: 0.01, headline: "The club site asked for a login I don't have.", source: "typed", models: ["claude-haiku-5-5"] },
    { ...base, id: "J4", text: "Research standing desks", status: "ceiling", created_at: T(-600), cost_usd: 2, headline: "This job has used $2. Continue?", source: "typed", models: ["claude-haiku-5-5", "claude-sonnet-5-5"] },
  ];
  const LIST = { schedules: [], jobs: JOBS, spent_usd: 4.38, missed: [], spent_today_usd: 0.52, spend_cap_usd: 5 };
  const ASK = { ...REQUESTS[0], id: "toolu_95", job: "J5", summary: "Send an email to Ms Lee", created_at: T(30) };
  const step = (seq: number, kind: string, extra: Record<string, unknown>) => ({
    seq,
    at: T(10 + seq / 10),
    kind,
    model: "claude-haiku-5-5",
    title: "",
    input: null,
    result_summary: null,
    result_full: null,
    thinking: null,
    status: "ok",
    duration_ms: null,
    input_tokens: 0,
    output_tokens: 0,
    cost_usd: 0,
    decided: null,
    answered_by: null,
    answered_at: null,
    ...extra,
  });
  const LONG = "I will read the note first and see what it covers. ".repeat(12);
  const STEPS = [
    step(1, "reasoning", { title: "Reasoning", thinking: LONG, input_tokens: 3400, output_tokens: 420, cost_usd: 0.0006 }),
    step(2, "tool", {
      title: "Opened a web page: Garden club newsletter, issue 2",
      input: '{"url":"https://news.garden.example/club/issue2"}',
      result_summary: "Page opened",
      duration_ms: 1600,
      decided: { auto: true, rule: "opening_page" },
    }),
    step(3, "error", {
      title: "Read a web page: the page didn't finish loading in 10 s. Tried again (2 of 3) and it worked",
      duration_ms: 4100,
      result_summary: "2,980 words",
    }),
    step(4, "route", { model: "claude-sonnet-5-5", title: "Switched to Sonnet: writing quiz-style questions needs a stronger model" }),
    step(5, "approval", {
      model: "claude-sonnet-5-5",
      title: "Schedule a repeating job: Quiz me on photosynthesis, tomorrow at 7:00 am",
      status: "approved",
      decided: { auto: false, rule: "repeating_job" },
      answered_by: "user",
      answered_at: T(10.6),
    }),
    step(6, "answer", { model: "claude-sonnet-5-5", title: "Final answer", result_summary: "Made 12 sourdough flashcards in a new Recipes tab." }),
  ];

  test("needs-you jobs come first, each row with its status, request, source, models, cost and headline", async ({ page }) => {
    await openPanel(page, { agent_jobs_list: LIST, agent_requests_list: [ASK] });
    await expect(page.getByRole("tab", { name: /Jobs/ })).toHaveAttribute("aria-selected", "true");
    const rows = page.locator("[data-testid^='job-row-']");
    await expect(rows).toHaveCount(5);
    expect(await rows.evaluateAll((els) => els.map((e) => e.getAttribute("data-testid")))).toEqual([
      "job-row-J5",
      "job-row-J4",
      "job-row-J1",
      "job-row-J2",
      "job-row-J3",
    ]);
    await expect(page.getByTestId("job-row-J5")).toContainText("Needs your OK");
    await expect(page.getByTestId("job-row-J5")).toContainText("Waiting for you: Send an email to Ms Lee");
    await expect(page.getByTestId("job-row-J4")).toContainText("Paused at $2");
    await expect(page.getByTestId("job-row-J4")).not.toContainText("This job has used $2. Continue?");
    const done = page.getByTestId("job-row-J2");
    await expect(done).toContainText("Done");
    await expect(done).toContainText("Spoken");
    await expect(done).toContainText("Haiku → Sonnet");
    await expect(done).toContainText("$0.08");
    await expect(done).toContainText("Made 12 sourdough flashcards in a new Recipes tab.");
    await expect(page.getByTestId("job-row-J3")).toContainText("Didn’t finish");
  });

  test("search finds jobs by request and by result", async ({ page }) => {
    await openPanel(page, { agent_jobs_list: LIST });
    const search = page.getByRole("searchbox", { name: "Search jobs and results" });
    await search.fill("flashcards");
    await expect(page.locator("[data-testid^='job-row-']")).toHaveCount(1);
    await search.fill("login");
    await expect(page.getByTestId("job-row-J3")).toBeVisible();
    await expect(page.locator("[data-testid^='job-row-']")).toHaveCount(1);
  });

  test("a job's timeline shows every step, folded, with Expand all; opening it marks it seen", async ({ page }) => {
    await openPanel(page, { agent_jobs_list: LIST, agent_job_steps: STEPS, agent_job_seen: null });
    await page.getByTestId("job-row-J2").click();
    const detail = page.getByTestId("job-detail");
    await expect(detail.getByRole("heading", { name: "Make flashcards from my recipe notes on sourdough" })).toBeVisible();
    await expect(detail.getByTestId("job-result")).toContainText("Made 12 sourdough flashcards in a new Recipes tab.");
    const run = detail.getByTestId("job-run");
    await expect(run).toContainText("Haiku 5.5 → Sonnet 5.5");
    await expect(run).toContainText("1 m 31 s");
    await expect(run).toContainText("36k in / 7.1k out");
    await expect(run).toContainText("$0.08");
    // vite dev runs effects twice (StrictMode); every read is for this job, and it is marked seen once.
    const reads = (await calls(page, "agent_job_steps")).map((c) => c.args);
    expect(reads.length).toBeGreaterThan(0);
    expect(reads.every((a) => a.job === "J2")).toBe(true);
    await expect.poll(async () => (await calls(page, "agent_job_seen")).map((c) => c.args)).toEqual([{ job: "J2" }]);

    await expect(detail.getByText("Every step (6)")).toBeVisible();
    await detail.getByRole("button", { name: "Show all steps" }).click();
    const steps = detail.getByTestId("job-steps").locator(":scope > li");
    await expect(steps).toHaveCount(6);
    await expect(steps.nth(0)).toContainText("Reasoning (Claude’s summary)");
    await expect(steps.nth(0).getByRole("button", { name: "more" })).toBeVisible();
    await expect(steps.nth(1)).toContainText("On its own");
    await expect(steps.nth(1)).toContainText("No ask needed: opening a page normally only reads it.");
    await expect(steps.nth(1)).not.toContainText("news.garden.example/club");
    await expect(steps.nth(2)).toContainText("Tried again (2 of 3)");
    await expect(steps.nth(3)).toContainText("Switched to Sonnet");
    await expect(steps.nth(4)).toContainText("Asks because it sets up a job that runs later on its own.");
    await expect(steps.nth(4)).toContainText("You approved");
    await expect(steps.nth(5)).toContainText("Final answer");
    await detail.getByRole("button", { name: "Expand all" }).click();
    await expect(steps.nth(1)).toContainText("news.garden.example/club");
    await expect(steps.nth(0).getByRole("button", { name: "less" })).toBeVisible();
    await expect(detail).toContainText("Reasoning is Claude’s own summary of its thinking.");
    await expect(detail.getByRole("button", { name: "Stop all" })).toHaveCount(0);
  });

  test("a waiting job's ask sits at its step in the timeline; the page opens on it, Allow and Deny in view", async ({ page }) => {
    const ask1 = { ...ASK, job: "J1" };
    const many = Array.from({ length: 6 }, (_, i) =>
      step(i + 1, "tool", { title: `Read a web page, part ${i + 1}`, result_summary: "Read it", duration_ms: 300 }),
    );
    await openPanel(page, {
      agent_state: { state: "waiting", badge: 1 },
      agent_jobs_list: LIST,
      agent_requests_list: [ask1],
      agent_job_steps: [
        ...many,
        step(7, "approval", { title: "Send an email to Ms Lee", status: "waiting", decided: { auto: false, rule: "sends_to_people" } }),
      ],
      agent_stop_all: 3,
    });
    await page.getByTestId("job-row-J1").click();
    const detail = page.getByTestId("job-detail");
    // The page opens on the ask: in view and focused before any click, the quiet steps still folded.
    const card = detail.getByTestId("request-toolu_95");
    await expect(card.getByRole("button", { name: "Allow" })).toBeInViewport({ ratio: 1 });
    await expect(card.getByRole("button", { name: "Deny" })).toBeInViewport({ ratio: 1 });
    await expect(card).toBeFocused();
    await expect(card.getByRole("button", { name: "Allow" })).not.toBeFocused();
    // As mocked: the ask is the waiting approval step's own card, not moved to the top. Showing every
    // step adds them above it, so it moves down; "Waiting for you below" (below) brings it back.
    await detail.getByRole("button", { name: "Show all steps" }).click();
    const steps = detail.getByTestId("job-steps").locator(":scope > li");
    await expect(steps).toHaveCount(7);
    await expect(steps.nth(6).getByTestId("request-toolu_95")).toHaveCount(1);
    await expect(steps.nth(6)).toContainText("Asks because it sends something to other people.");

    // Back at the top, "Waiting for you below" takes you to it again.
    await page.evaluate(() => document.querySelectorAll("*").forEach((el) => (el.scrollTop = 0)));
    await expect(card.getByRole("button", { name: "Allow" })).not.toBeInViewport();
    await detail.getByTestId("job-result").getByRole("button", { name: "Waiting for you below" }).click();
    await expect(card.getByRole("button", { name: "Allow" })).toBeInViewport({ ratio: 1 });
    await expect(card).toBeFocused();

    await detail.getByRole("button", { name: "Stop all" }).click();
    expect(await calls(page, "agent_stop_all")).toHaveLength(1);
    await expect(detail.getByRole("status").filter({ hasText: "Stopped" })).toHaveText("Stopped: 3 jobs and requests ended.");
  });

  test("an ask with no waiting step in its timeline still shows, at the end", async ({ page }) => {
    await openPanel(page, { agent_jobs_list: LIST, agent_requests_list: [ASK], agent_job_steps: [] });
    await page.getByTestId("job-row-J5").click();
    const detail = page.getByTestId("job-detail");
    const card = detail.getByTestId("request-toolu_95");
    await expect(card.getByRole("button", { name: "Allow" })).toBeInViewport({ ratio: 1 });
    await expect(detail.getByTestId("job-result")).toContainText("Waiting for you below");
  });

  test("a job paused at $2 asks to continue; Continue answers it", async ({ page }) => {
    await openPanel(page, { agent_jobs_list: LIST, agent_job_steps: [], agent_job_continue: null });
    await page.getByTestId("job-row-J4").click();
    const detail = page.getByTestId("job-detail");
    await expect(detail.getByText("This job has used $2.00. Continue?")).toBeVisible();
    await detail.getByRole("button", { name: "Continue" }).click();
    expect((await calls(page, "agent_job_continue")).map((c) => c.args)).toEqual([{ job: "J4", go: true }]);
  });

  test("a new step for the open job reads its steps again", async ({ page }) => {
    await openPanel(page, { agent_jobs_list: LIST, agent_job_steps: STEPS.slice(0, 2) });
    await page.getByTestId("job-row-J1").click();
    await expect(page.getByText("Every step (2)")).toBeVisible();
    const before = (await calls(page, "agent_job_steps")).length;
    await respond(page, "agent_job_steps", STEPS.slice(0, 3));
    await emit(page, "agent", { type: "Step", job: "J1", seq: 3 });
    await expect(page.getByText("Every step (3)")).toBeVisible();
    const afterOwn = (await calls(page, "agent_job_steps")).length;
    expect(afterOwn).toBeGreaterThan(before);
    // Another job's step reads nothing for this one.
    await emit(page, "agent", { type: "Step", job: "J9", seq: 1 });
    await page.waitForTimeout(200);
    const reads = (await calls(page, "agent_job_steps")).map((c) => c.args);
    expect(reads.length).toBe(afterOwn);
    expect(reads.every((a) => a.job === "J1")).toBe(true);
  });

  test("an older job with no steps shows its activity lines instead", async ({ page }) => {
    await openPanel(page, {
      agent_jobs_list: LIST,
      agent_job_steps: [],
      agent_log: [
        { id: 2, job: "J3", at: T(-59), text: "can_use_tool mcp__browseros__navigate_page toolu_01: allow" },
        { id: 1, job: "J1", at: T(41), text: "Started on Haiku" },
      ],
    });
    await page.getByTestId("job-row-J3").click();
    const detail = page.getByTestId("job-detail");
    await expect(detail.getByText("Opened a web page")).toBeVisible();
    await expect(detail.getByText("Started on Haiku")).toHaveCount(0);
    await expect(detail).not.toContainText("toolu_");
  });

  test("with no jobs, the empty state says how to start one", async ({ page }) => {
    await openPanel(page, { get_keybinds: [{ action: "agent", binding: "ctrl+alt+a" }] });
    await expect(page.getByText("Nothing here yet.")).toBeVisible();
    await page.getByText("How it asks first").click();
    await expect(page.getByText("Ask the agent above, or press Ctrl+Alt+A and say it. Every job and its steps show here.")).toBeVisible();
  });

  // Decision 71, on the Jobs tab now that the old Requests tab is gone (CoS, after #11): the empty
  // state says the agent asks first, with or without an agent key.
  const asksFirst = "It asks you first before things like sending to people, spending money or changing your accounts or settings. It goes by the button’s name and the page, so watch it on anything that matters. It can remove or rewrite a Dashboard block it made, that you haven’t edited or pinned, without asking, and that can’t be undone.";
  test("with no jobs, the empty state says what the agent asks about and what it can remove for good (decision 71, d332)", async ({ page }) => {
    await openPanel(page, { get_keybinds: [{ action: "agent", binding: "ctrl+alt+a" }] });
    await page.getByText("How it asks first").click();
    await expect(page.getByText(asksFirst, { exact: true })).toBeVisible();
  });

  test("with no agent key, the empty state still says the agent asks first (decision 71)", async ({ page }) => {
    await openPanel(page, { get_keybinds: [{ action: "dictation", binding: "ctrl+alt+d" }] });
    await page.getByText("How it asks first").click();
    await expect(page.getByText(asksFirst, { exact: true })).toBeVisible();
  });
});

test.describe("t6-31 (decision 70): results delivery, the badge and opening a job from its notice", () => {
  const JOB = {
    id: "J7",
    text: "Summarise my unread club emails",
    status: "done",
    created_at: new Date().toISOString(),
    due_at: null,
    late: false,
    cost_usd: 0.003,
    headline: "3 need replies.",
    source: "schedule",
    models: ["claude-haiku-5-5"],
    seen: false,
  };
  const LIST = { schedules: [], jobs: [JOB], spent_usd: 0, missed: [], spent_today_usd: 0, spend_cap_usd: 5 };

  test("the sidebar's Agent item carries the core's badge (asks, $2 pauses and unseen results)", async ({ page }) => {
    await mockTauri(page, { agent_state: { state: "waiting", badge: 3 } });
    await page.goto("/");
    const agent = (await openMenu(page)).getByRole("button", { name: /^Agent/ });
    await expect(agent).toContainText("3");
    await expect(agent).toHaveAccessibleName("Agent, 3 things need you");
    await emit(page, "agent", { type: "State", state: "idle", badge: 0 });
    await expect(agent).toHaveAccessibleName("Agent");
  });

  // Q5 (the orchestrator's answer): the badge still counts unopened finished jobs, and says so.
  test("the badge's tooltip and name say what it counts", async ({ page }) => {
    await mockTauri(page, {
      agent_state: { state: "waiting", badge: 3, detail: null, parts: { asks: 1, paused: 0, unopened: 2 } },
    });
    await page.goto("/");
    const agent = (await openMenu(page)).getByRole("button", { name: /^Agent/ });
    const words = "3 waiting: 1 approval, 2 finished jobs you haven't opened";
    await expect(agent).toHaveAccessibleName(`Agent, ${words}`);
    await expect(agent.locator("span[aria-hidden='true'][title]")).toHaveAttribute("title", words);
    await emit(page, "agent", {
      type: "State",
      state: "idle",
      badge: 1,
      detail: null,
      parts: { asks: 0, paused: 0, unopened: 1 },
    });
    await expect(agent).toHaveAccessibleName("Agent, 1 waiting: 1 finished job you haven't opened");
  });

  test("a notice's job opens from anywhere in the app", async ({ page }) => {
    await mockTauri(page, { agent_state: IDLE, agent_jobs_list: LIST, agent_job_steps: [], agent_job_seen: null });
    await page.goto("/");
    await expect(page.getByTestId("route-agent")).toHaveCount(0);
    await emit(page, "agent-open-panel", { job: "J7" });
    const detail = page.getByTestId("job-detail");
    await expect(detail.getByRole("heading", { name: "Summarise my unread club emails" })).toBeVisible();
    await expect(detail.getByTestId("job-result")).toContainText("3 need replies.");
  });

  // Dict Backend ccf32a1: a notice click goes through the tray's main-section key "agent/job/<id>"
  // (VB C2): to a running window as the main-section event, to a window still starting through
  // take_main_section.
  test("a notice's main-section key agent/job/<id> opens that job, in a running window", async ({ page }) => {
    await mockTauri(page, { agent_state: IDLE, agent_jobs_list: LIST, agent_job_steps: [], agent_job_seen: null });
    await page.goto("/");
    await expect(menuPill(page)).toBeVisible();
    await emit(page, "main-section", { section: "agent/job/J7" });
    const detail = page.getByTestId("job-detail");
    await expect(detail.getByRole("heading", { name: "Summarise my unread club emails" })).toBeVisible();
    await expect(detail.getByTestId("job-result")).toContainText("3 need replies.");
  });

  test("a notice's main-section key agent/job/<id> opens that job on a cold start", async ({ page }) => {
    await mockTauri(page, {
      agent_state: IDLE,
      agent_jobs_list: LIST,
      agent_job_steps: [],
      agent_job_seen: null,
      take_main_section: "agent/job/J7",
    });
    await page.goto("/");
    await expect(page.getByTestId("job-detail").getByRole("heading", { name: "Summarise my unread club emails" })).toBeVisible();
  });

  test("a summary notice's main-section key agent opens just the Agent page", async ({ page }) => {
    await mockTauri(page, { agent_state: IDLE, agent_jobs_list: LIST, agent_job_steps: [], take_main_section: "agent" });
    await page.goto("/");
    await expect(page.getByTestId("route-agent")).toBeVisible();
    await expect(page.getByTestId("job-detail")).toHaveCount(0);
  });

  test("a notice's job opens when the Agent page is already showing", async ({ page }) => {
    await openPanel(page, { agent_jobs_list: LIST, agent_job_steps: [], agent_job_seen: null });
    await emit(page, "agent-open-panel", { job: "J7" });
    await expect(page.getByTestId("job-detail").getByRole("heading", { name: "Summarise my unread club emails" })).toBeVisible();
  });
});

test.describe("t6-31 VC Lows (L1-L4, L6), at 720x600", () => {
  test.use({ viewport: { width: 720, height: 600 } });
  const T = (min: number) => new Date(Date.parse("2026-12-01T09:00:00Z") + min * 60_000).toISOString();
  const job = (id: string, extra: Record<string, unknown>) => ({
    id,
    text: `Job ${id}`,
    status: "done",
    created_at: T(0),
    due_at: null,
    late: false,
    cost_usd: 0.01,
    seen: true,
    source: "typed",
    models: ["claude-haiku-5-5"],
    ...extra,
  });
  const list = (jobs: unknown[]) => ({ schedules: [], jobs, spent_usd: 0, missed: [], spent_today_usd: 0, spend_cap_usd: 5 });
  const step = (seq: number, extra: Record<string, unknown>) => ({
    seq,
    at: T(seq),
    kind: "tool",
    model: "claude-haiku-5-5",
    title: `Step ${seq}`,
    input: null,
    result_summary: "ok",
    result_full: null,
    thinking: null,
    status: "ok",
    duration_ms: 100,
    input_tokens: 0,
    output_tokens: 0,
    cost_usd: 0,
    decided: null,
    answered_by: null,
    answered_at: null,
    ...extra,
  });

  test("L6: the badge is the core's; the UI adds nothing", async ({ page }) => {
    await mockTauri(page, {
      agent_state: { state: "waiting", badge: 2 },
      agent_jobs_list: list([job("A", { seen: false }), job("B", { seen: false })]),
    });
    await page.goto("/");
    const agent = (await openMenu(page)).getByRole("button", { name: /^Agent/ });
    await expect(agent).toHaveAccessibleName("Agent, 2 things need you");
    await emit(page, "agent", { type: "State", state: "idle", badge: 0 });
    await expect(agent).toHaveAccessibleName("Agent");
  });

  test("L1: the $2 pause shows what the job really spent; a failed answer can be tried again", async ({ page }) => {
    await openPanel(page, {
      agent_jobs_list: list([job("C", { status: "ceiling", cost_usd: 2.13, headline: "This job has used $2. Continue?" })]),
      agent_job_steps: [],
      agent_job_continue: { __error: "core busy" },
    });
    await page.getByTestId("job-row-C").click();
    const detail = page.getByTestId("job-detail");
    await expect(detail.getByText("This job has used $2.13. Continue?")).toBeVisible();
    await detail.getByRole("button", { name: "Continue" }).click();
    await expect(detail.getByRole("alert")).toHaveText("Couldn’t answer: core busy");
    await respond(page, "agent_job_continue", null);
    await detail.getByRole("button", { name: "Continue" }).click();
    expect((await calls(page, "agent_job_continue")).map((c) => c.args)).toEqual([
      { job: "C", go: true },
      { job: "C", go: true },
    ]);
    await expect(detail.getByRole("status").filter({ hasText: "Continuing" })).toBeVisible();
  });

  test("L1: a later $2 pause asks again, with nothing stale from the last answer", async ({ page }) => {
    await openPanel(page, {
      agent_jobs_list: list([job("C", { status: "ceiling", cost_usd: 2 })]),
      agent_job_steps: [],
      agent_job_continue: null,
    });
    await page.getByTestId("job-row-C").click();
    const detail = page.getByTestId("job-detail");
    await detail.getByRole("button", { name: "Continue" }).click();
    await expect(detail.getByRole("status").filter({ hasText: "Continuing" })).toBeVisible();
    await respond(page, "agent_jobs_list", list([job("C", { status: "running", cost_usd: 3 })]));
    await emit(page, "agent", { type: "State", state: "busy", badge: 0 });
    await expect(detail.getByText("Still working.", { exact: false })).toBeVisible();
    await respond(page, "agent_jobs_list", list([job("C", { status: "ceiling", cost_usd: 4.02 })]));
    await emit(page, "agent", { type: "State", state: "waiting", badge: 1 });
    await expect(detail.getByText("This job has used $4.02. Continue?")).toBeVisible();
    await expect(detail.getByRole("button", { name: "Continue" })).toBeVisible();
    await expect(detail.getByText("Continuing", { exact: false })).toHaveCount(0);
  });

  test("L8: a later pause's row asks to continue past what the job has really spent", async ({ page }) => {
    await openPanel(page, { agent_jobs_list: list([job("C", { status: "ceiling", cost_usd: 4.02 })]) });
    await expect(page.getByTestId("job-row-C")).toContainText("Waiting for you: continue past $4.02?");
    await expect(page.getByTestId("job-row-C")).not.toContainText("past $2?");
    await expect(page.getByTestId("job-row-C")).toContainText("Paused at $4.02");
  });

  test("L2: steps that fail to load say so and can be read again", async ({ page }) => {
    await openPanel(page, { agent_jobs_list: list([job("D", {})]), agent_job_steps: { __error: "database is locked" } });
    await page.getByTestId("job-row-D").click();
    const detail = page.getByTestId("job-detail");
    const alert = detail.getByRole("alert").filter({ hasText: "database is locked" });
    await expect(alert).toContainText("Couldn't load this job's steps");
    await expect(detail.getByText("No steps recorded for this job yet.")).toHaveCount(0);
    await respond(page, "agent_job_steps", [step(1, {})]);
    await alert.getByRole("button", { name: "Try again" }).click();
    await expect(detail.getByText("Every step (1)")).toBeVisible();
  });

  test("L3: opening another job starts fresh: its own fold state, its own seen", async ({ page }) => {
    await openPanel(page, {
      agent_jobs_list: list([job("E", { seen: false }), job("F", { seen: false, created_at: T(-5) })]),
      agent_job_steps: [step(1, {}), step(2, {})],
      agent_job_seen: null,
    });
    await page.getByTestId("job-row-E").click();
    const expand = page.getByTestId("job-detail").getByRole("button", { name: "Expand all" });
    await expand.click();
    await expect(page.getByTestId("job-detail").getByRole("button", { name: "Collapse all" })).toHaveAttribute("aria-pressed", "true");
    await emit(page, "agent-open-panel", { job: "F" });
    const detail = page.getByTestId("job-detail");
    await expect(detail.getByRole("heading", { name: "Job F" })).toBeVisible();
    await expect(detail.getByRole("button", { name: "Expand all" })).toHaveAttribute("aria-pressed", "false");
    await expect.poll(async () => (await calls(page, "agent_job_seen")).map((c) => c.args)).toEqual([{ job: "E" }, { job: "F" }]);
  });

  test("VB e375b0e: open-panel with { job: null } just opens the Agent page; with a job, its detail", async ({ page }) => {
    await mockTauri(page, { agent_state: IDLE, agent_jobs_list: list([job("H", {})]), agent_job_steps: [] });
    await page.goto("/");
    await emit(page, "agent-open-panel", { job: null });
    await expect(page.getByTestId("route-agent")).toBeVisible();
    await expect(page.getByTestId("job-detail")).toHaveCount(0);
    await emit(page, "agent-open-panel", { job: "H" });
    await expect(page.getByTestId("job-detail").getByRole("heading", { name: "Job H" })).toBeVisible();
  });

  test("L4: the empty state names your own agent key, or none if there isn't one", async ({ page }) => {
    await openPanel(page, { get_keybinds: [{ action: "agent", binding: "ctrl+shift+space" }] });
    await page.getByText("How it asks first").click();
    await expect(page.getByText("Ask the agent above, or press Ctrl+Shift+Space and say it. Every job and its steps show here.")).toBeVisible();
  });

  test("L4: with no agent key set, the empty state doesn't name one", async ({ page }) => {
    await openPanel(page, { get_keybinds: [{ action: "dictation", binding: "ctrl+alt+d" }] });
    await page.getByText("How it asks first").click();
    await expect(page.getByText("Ask the agent above. Every job and its steps show here.")).toBeVisible();
    await expect(page.getByTestId("route-agent")).not.toContainText("Ctrl+Alt+A");
  });

  test("L4: reading and Tellwright's own steps say why they needed no ask", async ({ page }) => {
    await openPanel(page, {
      agent_jobs_list: list([job("G", {})]),
      agent_job_steps: [
        step(1, { title: "Searched the page", decided: { auto: true, rule: "reading" } }),
        step(2, { title: "Added a block", decided: { auto: true, rule: "whisper" } }),
      ],
    });
    await page.getByTestId("job-row-G").click();
    const steps = page.getByTestId("job-steps").locator(":scope > li");
    await expect(steps.nth(0)).toContainText("No ask needed: reading and searching don’t change anything.");
    await expect(steps.nth(1)).toContainText("No ask needed: it changes nothing you already have in Tellwright.");
    await expect(page.getByTestId("job-steps")).not.toContainText("under your autonomy rule");
  });

  test("decision 79: an older script that ran on its own claims nothing about what it did", async ({ page }) => {
    await openPanel(page, {
      agent_jobs_list: list([job("S", {})]),
      agent_job_steps: [step(1, { title: "Ran a script on a page", decided: { auto: true, rule: "read_only_script" } })],
    });
    await page.getByTestId("job-row-S").click();
    const steps = page.getByTestId("job-steps");
    await expect(steps).toContainText("No ask needed under your autonomy rule.");
    await expect(steps).not.toContainText("only reads");
  });
});
