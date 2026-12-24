// The pictures for the README of the open-source copy: light at 1040 wide, plus Home in dark.
// Demo data only, at a fixed weekday mid-morning, each file under 400 KB and with no text in it that
// a scan of the export cannot read (no tEXt, zTXt, iTXt or eXIf chunk).
// Skipped unless README_CAPTURE=1; DESIGN_OUT picks the folder.
import { readFileSync } from "node:fs";
import { expect, test, type Page } from "@playwright/test";
import { AGENT, ASK, step } from "./support/designFixtures";
import { goSection, menuPill, openMenu } from "./support/menu";
import { mockIpc, openMeeting } from "./support/meetingsMock";
import { richMeetings } from "./support/richMeetings";
import { answerChats, RICH, RICH_TABS, RICH_TODAY } from "./support/richSample";
import { mockTauri, type Responses } from "./support/tauri";

test.skip(!process.env.README_CAPTURE, "set README_CAPTURE=1 to capture the README pictures");

const OUT = process.env.DESIGN_OUT ?? "test-results/readme";
const LIMIT = 400 * 1024;

// No picture may show where it was made: US English, and the clock in UTC whatever the PC is set to.
test.use({ locale: "en-US", timezoneId: "UTC" });

// The shared fixtures count back from the real clock: moved, as one, to a Wednesday at 10:30.
const NOW = new Date(Date.UTC(2026, 11, 16, 10, 30));
const SHIFT = NOW.getTime() - Date.now();
function dated<T>(value: T): T {
  if (typeof value === "string") return (/^\d{4}-\d\d-\d\dT\d\d:/.test(value) ? new Date(Date.parse(value) + SHIFT).toISOString() : value) as T;
  if (Array.isArray(value)) return value.map(dated) as T;
  if (value && typeof value === "object") return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, dated(v)])) as T;
  return value;
}
const ago = (minutes: number) => new Date(NOW.getTime() - minutes * 60_000).toISOString();

/** As the app ships: the agent online, everything else on this PC. */
const AI_CONFIG = {
  features: ["live_speech", "final_speech", "writing", "rulesheet", "meeting_speech", "meeting_summary", "agent"].map((feature) => {
    const online = feature === "agent";
    return {
      feature,
      choice: { source: online ? "online" : "builtin", provider: online ? "anthropic" : "", api: online ? "anthropic" : "openai", base_url: "", model: "", gguf_path: null, context_tokens: null, price: null, allow_http: false },
      sources: ["off", "builtin", "local_server", "online"],
      state: "ready",
      has_key: online,
      key_from_env: false,
      not_tested: false,
      runs_on: online ? { local: false, name: "Anthropic" } : { local: true, name: "" },
    };
  }),
  providers: [{ id: "anthropic", name: "Anthropic", source: "online", api: "anthropic", base_url: "https://api.anthropic.com/v1", text: true, speech: false, needs_key: true, can_list_models: true }],
};

const SETTINGS = {
  onboarding_completed: true,
  selected_model: "",
  debug_mode: false,
  post_process_enabled: false,
  bindings: { transcribe: { id: "transcribe", name: "Dictate", description: "", default_binding: "ctrl+alt+d", current_binding: "ctrl+alt+d" } },
};

const BASE: Responses = {
  get_app_settings: SETTINGS,
  get_keybinds: [
    { action: "dictation", binding: "ctrl+alt+d" },
    { action: "agent", binding: "ctrl+alt+a" },
    { action: "meeting", binding: "ctrl+alt+shift+m" },
  ],
  get_ai_config: AI_CONFIG,
  "plugin:app|version": "0.4.0",
};

const HOME: Responses = {
  ...BASE,
  agent_state: { state: "waiting", badge: 2, detail: null },
  agent_quick_read: {
    running: [{ job: "j1", thread: "t1", title: "Compare three monitors for the desk", step: "Reading prices", waiting: true }],
    recent: [{ thread: "t2", title: "Email the table to Sam", status: "needs_you", at: ago(25) }],
    waiting: 2,
  },
  agent_dashboard_get: { tabs: RICH_TABS, blocks: dated(RICH_TODAY) },
};

const APP: Responses = { ...dated(RICH), ...BASE };

// The agent's page and its ask: the shared jobs, one request, and steps that belong to that request
// (the shared steps are a bus timetable's).
const ASKING: Responses = {
  ...dated(AGENT),
  ...BASE,
  agent_state: { state: "waiting", badge: 2 },
  agent_requests_list: dated([ASK]),
  agent_job_steps: dated([
    step(1, "route", { title: "Started on Haiku 5.5", result_summary: "A short web task" }),
    step(2, "reasoning", { thinking: "Ms Lee asked about Friday. I'll open the message and write a short reply." }),
    step(3, "tool", { title: "Opened a web page", result_summary: "mail.google.com", decided: { auto: true, rule: "opening_page" } }),
    step(4, "tool", { title: "Searched the page", result_summary: "Found Ms Lee's message", decided: { auto: true, rule: "reading" } }),
    step(5, "approval", { title: 'Click "Send" in Gmail', status: "waiting", request_id: "toolu_01" }),
  ]),
};

async function start(page: Page, height: number, scheme: "light" | "dark" = "light") {
  await page.clock.setFixedTime(NOW);
  await page.setViewportSize({ width: 1040, height });
  await page.emulateMedia({ colorScheme: scheme });
}

/** The app window with `responses`, on the section named. */
async function openApp(page: Page, responses: Responses, section: string) {
  await mockTauri(page, responses);
  await answerChats(page);
  await page.goto("/");
  await expect(menuPill(page)).toBeVisible();
  await goSection(page, section);
}

/** The chunk names of a PNG, in order. */
function chunks(png: Buffer) {
  const names: string[] = [];
  for (let at = 8; at < png.length; at += 12 + png.readUInt32BE(at)) names.push(png.toString("latin1", at + 4, at + 8));
  return names;
}

/** Takes the picture once the underline and the ring have drawn themselves, weighs it and opens it. */
async function picture(page: Page, name: string, clip?: { x: number; y: number; width: number; height: number }) {
  await page.waitForTimeout(1500);
  const path = `${OUT}/${name}.png`;
  await page.screenshot({ path, animations: "disabled", clip });
  const png = readFileSync(path);
  expect(png.length, `${name}.png is over 400 KB`).toBeLessThan(LIMIT);
  expect(chunks(png).filter((c) => /^(tEXt|zTXt|iTXt|eXIf)$/.test(c)), `${name}.png carries text`).toEqual([]);
}

for (const [name, scheme] of [["home", "light"], ["home-dark", "dark"]] as const)
  test(name, async ({ page }) => {
    await start(page, 1100, scheme);
    await mockTauri(page, HOME);
    await page.goto("/");
    await (await openMenu(page)).getByRole("button", { name: /^(Home|Dashboard)/ }).first().click();
    await expect(page.locator(".home-top .w-lede")).toContainText("2 things need you.");
    const board = page.getByTestId("route-dashboard");
    await expect(board.locator(".dash-cell[data-block-id]").first()).toBeVisible();
    await expect(board.locator(".dash-skeleton")).toHaveCount(0);
    await expect(menuPill(page)).toHaveAttribute("aria-expanded", "false");
    await picture(page, name);
  });

test("dictation", async ({ page }) => {
  await start(page, 720);
  await openApp(page, { ...APP, agent_state: { state: "idle", badge: 0 } }, "Dictation");
  await expect(page.getByRole("list", { name: "Modes" })).toBeVisible();
  await picture(page, "dictation");
});

test("meeting summary", async ({ page }) => {
  await start(page, 1060);
  await mockIpc(page, dated(richMeetings()));
  await openMeeting(page, /Launch readiness/);
  await expect(page.locator(".meeting-lead")).toContainText("The launch moves to March 3rd");
  // The clock time the data is dated for: it shows otherwise if the page is not on UTC.
  await expect(page.getByText(/Today at 9:30 AM/)).toBeVisible();
  await expect(page.locator(".meeting-tasks li")).toHaveCount(8);
  await expect(menuPill(page)).toHaveAttribute("aria-expanded", "false");
  await picture(page, "meeting");
});

test("agent page", async ({ page }) => {
  await start(page, 902);
  await openApp(page, ASKING, "Agent");
  await expect(page.getByTestId("job-row-J1")).toBeVisible();
  await picture(page, "agent");
});

test("the agent asking first", async ({ page }) => {
  await start(page, 860);
  await openApp(page, ASKING, "Agent");
  await page.getByTestId("job-row-J1").click();
  await expect(page.getByTestId("request-toolu_01")).toBeInViewport({ ratio: 1 });
  await picture(page, "agent-ask");
});

test("agent menu open", async ({ page }) => {
  await start(page, 600);
  await page.setViewportSize({ width: 420, height: 600 });
  await mockTauri(
    page,
    {
      ...BASE,
      agent_state: { state: "busy", badge: 0, detail: null },
      agent_quick_read: {
        running: [{ job: "j1", thread: "t1", title: "Compare three monitors for the desk", step: "Reading prices on the third page", waiting: false }],
        recent: [
          { thread: "t3", title: "Email the table to Sam", status: "needs_you", at: ago(25) },
          { thread: "t4", title: "Find the February invoice", status: "done", at: ago(70) },
        ],
        waiting: 1,
      },
    },
    "agent-icon",
  );
  await page.goto("/agent-icon.html");
  await page.addStyleTag({ content: "html { background: #e9edf1 !important; }" });
  await page.getByRole("button", { name: /^Agent/ }).click();
  const menu = page.getByRole("dialog", { name: "Agent actions" });
  await expect(menu).toContainText("Reading prices");
  // It unfolds from the pen: measured only once it has arrived.
  await page.waitForTimeout(1500);
  const top = await menu.boundingBox();
  // The panel and the pen under it, without the empty window above them.
  const y = Math.max(0, top!.y - 24);
  await picture(page, "agent-menu", { x: 0, y, width: 420, height: 600 - y });
});

test("ai models", async ({ page }) => {
  await start(page, 1000);
  await openApp(page, { ...APP, agent_state: { state: "idle", badge: 0 } }, "Settings");
  await page.getByRole("navigation", { name: "Settings" }).getByRole("button", { name: "AI models", exact: true }).click();
  await expect(page.getByRole("heading", { level: 1, name: "AI models" })).toBeVisible();
  await expect(page.getByText("Weekly rulesheet")).toBeVisible();
  await picture(page, "ai-models");
});

test("setup", async ({ page }) => {
  await start(page, 800);
  await mockTauri(page, {
    ...BASE,
    get_app_settings: { onboarding_completed: false, selected_model: "", bindings: {}, debug_mode: false },
    get_windows_microphone_permission_status: { supported: true, overall_access: "allowed", device_access: "allowed", app_access: "allowed", desktop_app_access: "allowed" },
    get_available_microphones: [{ index: "0", name: "Desk microphone", is_default: true }],
    get_selected_microphone: "default",
    work_mode_get: false,
    agent_key_present: false,
  });
  await page.addInitScript(() => localStorage.setItem("whisper.firstrun", JSON.stringify({ step: "welcome", reached: "welcome" })));
  await page.goto("/");
  await expect(page.getByRole("heading", { level: 1, name: "Welcome to Tellwright" })).toBeVisible();
  await picture(page, "setup");
});

// The pill is the app's own overlay. The mail window behind it is drawn here: the overlay is a
// see-through window over whatever the person is typing in, so on its own it sits on nothing.
test("the pill over a text box", async ({ page }) => {
  await page.setViewportSize({ width: 1040, height: 720 });
  await page.emulateMedia({ colorScheme: "light" });
  await mockTauri(page, BASE, "overlay");
  await page.goto("/overlay.html");
  await page.waitForFunction(() => {
    const w = window as unknown as { __mock: { listeners: Record<string, number[]> } };
    return (w.__mock.listeners.overlay ?? []).length > 0;
  });
  await page.evaluate(() => {
    document.documentElement.style.background = "#e9edf1";
    const behind = document.createElement("div");
    behind.setAttribute("aria-hidden", "true");
    behind.style.cssText = "position:fixed;left:140px;top:28px;width:680px;height:372px;z-index:-1;background:#fff;border:1px solid #d5dbe1;border-radius:12px;font:14px system-ui,sans-serif;color:#5b646d";
    const line = (text: string, top: number) => {
      const row = document.createElement("div");
      row.textContent = text;
      row.style.cssText = `position:absolute;left:40px;right:40px;top:${top}px;padding-bottom:8px;border-bottom:1px solid #e6e9ed`;
      behind.append(row);
    };
    line("To: Ms Lee", 18);
    line("Subject: Project meeting", 54);
    document.body.prepend(behind);
  });
  await page.evaluate(async () => {
    const w = window as unknown as Record<string, unknown> & { __mock: { listeners: Record<string, number[]> } };
    const send = (name: string, payload: unknown) => {
      for (const id of w.__mock.listeners[name] ?? []) (w[`_${id}`] as (e: unknown) => void)?.({ event: name, id: 0, payload });
    };
    for (const payload of [
      { type: "Show", placement: "over", rect: { x: 180, y: 120, width: 600, height: 80 } },
      { type: "Mode", label: "email" },
      { type: "Live", done: "Could we meet on Friday to talk about ", partial: "the project" },
    ]) {
      send("overlay", payload);
      await new Promise((done) => setTimeout(done, 60));
    }
  });
  await expect(page.getByTestId("overlay-live")).toContainText("the project");
  // As the core does while it listens, twenty times a second: one reading alone dies away before the
  // picture is taken, and a flat line looks like nothing is being heard.
  await page.evaluate(() => {
    const w = window as unknown as Record<string, unknown> & { __mock: { listeners: Record<string, number[]> } };
    const payload = Array.from({ length: 14 }, (_, i) => 0.25 + 0.55 * Math.abs(Math.sin(i * 1.7)));
    setInterval(() => {
      for (const id of w.__mock.listeners["mic-level"] ?? []) (w[`_${id}`] as (e: unknown) => void)?.({ event: "mic-level", id: 0, payload });
    }, 50);
  });
  await picture(page, "pill", { x: 100, y: 0, width: 760, height: 430 });
});
