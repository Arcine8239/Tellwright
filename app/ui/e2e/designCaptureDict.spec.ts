import { expect, test, type Page } from "@playwright/test";
import { mockTauri, type Responses } from "./support/tauri";
import { AGENT, SCRIPT_ASK, STEPS } from "./support/designFixtures";
import { answerChats, RICH } from "./support/richSample";
import { baseState, mockIpc, openMeetings } from "./support/meetingsMock";
import { goSection, menuPill, openMenu } from "./support/menu";

// Design-pass captures for Dictation FE's surfaces (the CoS's "perfect app" pass, punch list P1):
// Agent, Dictation, Settings and the overlay, light and dark, at 1040x720 and 720x600. Capture only:
// it checks that each screen rendered, nothing more. Skipped unless DESIGN_CAPTURE=1, so it never
// joins the normal suite. DESIGN_OUT picks the folder (default test-results/design-dict).
test.skip(!process.env.DESIGN_CAPTURE, "set DESIGN_CAPTURE=1 to capture the design-pass screens");

const SIZES = [
  { name: "1040", width: 1040, height: 720 },
  { name: "720", width: 720, height: 600 },
] as const;
const SCHEMES = ["light", "dark"] as const;

const WITH_KEYS = {
  onboarding_completed: true,
  selected_model: "",
  debug_mode: false,
  post_process_enabled: false,
  bindings: { transcribe: { id: "transcribe", name: "Dictate", description: "", default_binding: "ctrl+alt+d", current_binding: "ctrl+alt+d" } },
};

async function shot(page: Page, name: string, size: string, scheme: string) {
  await page.waitForTimeout(350);
  const out = process.env.DESIGN_OUT ?? "test-results/design-dict";
  await page.screenshot({ animations: "disabled", path: `${out}/${name}-${size}-${scheme}.png`, fullPage: true });
}

const slug = (s: string) => s.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "");

/** Every feature on this PC, so the AI models page has something to show. */
const AI_CONFIG = {
  features: ["live_speech", "final_speech", "writing", "rulesheet", "meeting_speech", "meeting_summary", "agent"].map((feature) => ({
    feature,
    choice: { source: "builtin", provider: "", api: "openai", base_url: "", model: "", gguf_path: null, context_tokens: null, price: null, allow_http: false },
    sources: ["off", "builtin", "local_server", "online"],
    state: "ready",
    has_key: false,
    key_from_env: false,
    not_tested: false,
    runs_on: { local: true, name: "" },
  })),
  providers: [],
};

async function openApp(page: Page, responses: Responses) {
  await page.goto("about:blank");
  // The core always answers with one of the choices (30 by default): without it "Turn off after"
  // is drawn with nothing marked, which the app can't show.
  await mockTauri(page, { get_ai_config: AI_CONFIG, work_mode_idle_get: "30", ...responses });
  await answerChats(page);
  await page.goto("/");
  await expect(menuPill(page)).toBeVisible();
}

/** A section in the sidebar; a settings page sits behind its Settings entry. */
async function section(page: Page, name: string | RegExp) {
  const nav = await openMenu(page);
  const item = nav.getByRole("button", { name });
  const inMenu = (await item.count()) > 0;
  await (inMenu ? item.first() : nav.getByRole("button", { name: "Settings" })).click();
  // The menu folds a moment after a pick; the next open must not find it still closing.
  await expect(menuPill(page)).toHaveAttribute("aria-expanded", "false");
  if (!inMenu) await page.getByRole("navigation", { name: "Settings" }).getByRole("button", { name }).first().click();
}

/* ---- The app window: Agent, Dictation, Settings --------------------------------------------- */

for (const size of SIZES) {
  for (const scheme of SCHEMES) {
    test(`app ${size.name} ${scheme}`, async ({ page }) => {
      test.setTimeout(240_000);
      await page.setViewportSize({ width: size.width, height: size.height });
      await page.emulateMedia({ colorScheme: scheme });

      // Agent: the list, a waiting job, a finished job, the $2 pause, the tabs and the empty state.
      await openApp(page, RICH);
      await section(page, /^Agent/);
      await expect(page.getByTestId("route-agent")).toBeVisible();
      await shot(page, "a01-jobs", size.name, scheme);
      // Waiting on the approval: nothing has happened after it yet.
      await openApp(page, { ...RICH, agent_job_steps: STEPS.filter((s) => s.seq <= 5) });
      await section(page, /^Agent/);
      await page.getByTestId("job-row-J1").click();
      await expect(page.getByTestId("request-toolu_01")).toBeInViewport({ ratio: 1 });
      await shot(page, "a02-job-waiting", size.name, scheme);
      await openApp(page, RICH);
      await section(page, /^Agent/);
      await page.getByTestId("job-row-J4").click();
      await page.getByRole("button", { name: "Expand all" }).click();
      await shot(page, "a03-job-done-expanded", size.name, scheme);
      await page.getByRole("button", { name: "Jobs", exact: true }).click();
      await page.getByTestId("job-row-J2").click();
      await shot(page, "a04-job-ceiling", size.name, scheme);
      await page.getByRole("button", { name: "Jobs", exact: true }).click();
      await page.getByRole("button", { name: "Full activity log" }).click();
      await shot(page, "a05-activity", size.name, scheme);
      // The chats: the newest holds a table and an approval.
      await openApp(page, RICH);
      await section(page, /^Agent/);
      await page.getByRole("tab", { name: "Chat" }).click();
      await shot(page, "a10-chat", size.name, scheme);
      // A script ask in its job (decision 79): the code block, the why line and the summary.
      await openApp(page, { ...AGENT, agent_requests_list: [SCRIPT_ASK] });
      await section(page, /^Agent/);
      await page.getByTestId("job-row-J1").click();
      await expect(page.getByTestId("request-toolu_02")).toBeVisible();
      await page.getByTestId("request-toolu_02").scrollIntoViewIfNeeded();
      await shot(page, "a09-script-ask", size.name, scheme);
      for (const tab of ["Scheduled", "Shortcuts"]) {
        await openApp(page, AGENT);
        await section(page, /^Agent/);
        await page.getByRole("tab", { name: tab }).click();
        await shot(page, `a06-${slug(tab)}`, size.name, scheme);
      }
      await openApp(page, { agent_state: { state: "idle", badge: 0 }, get_keybinds: AGENT.get_keybinds });
      await section(page, /^Agent/);
      await shot(page, "a07-empty", size.name, scheme);
      await openApp(page, { ...AGENT, agent_state: { state: "off", badge: 0 } });
      await section(page, /^Agent/);
      await shot(page, "a08-work-mode-off", size.name, scheme);

      // Dictation: its page, then every page behind a row.
      await openApp(page, RICH);
      await section(page, /^Dictation/);
      const sub = page.getByRole("navigation", { name: "Dictation settings" });
      await expect(sub).toBeVisible();
      await expect(page.getByRole("list", { name: "Modes" })).toBeVisible(); // its rows open pages too
      const pages = await sub.getByRole("button").allInnerTexts();
      await shot(page, "d00-dictation", size.name, scheme);
      for (const [i, label] of pages.entries()) {
        if (i > 0) await page.getByRole("button", { name: "Back", exact: true }).click();
        await sub.getByRole("button").nth(i).click();
        await shot(page, `d${String(i + 1).padStart(2, "0")}-${slug(label.split("\n")[0]!)}`, size.name, scheme);
      }

      // Settings: every settings page.
      await openApp(page, RICH);
      await goSection(page, "Settings");
      const settings = page.getByRole("navigation", { name: "Settings" });
      const labels = (await settings.getByRole("button").allInnerTexts()).map((l) => l.split("\n")[0].trim());
      for (const label of labels) {
        await goSection(page, "Settings");
        await settings.getByRole("button", { name: label, exact: true }).click();
        await shot(page, `s-${slug(label)}`, size.name, scheme);
      }

      // Cross-screen pass: Meetings (empty) and the Dashboard, empty and with a row of tabs.
      await goSection(page, "Meetings");
      await shot(page, "m-meetings", size.name, scheme);
      // An empty Home as the core answers it, with the dictation keys saved.
      await openApp(page, { ...RICH, get_app_settings: WITH_KEYS, agent_dashboard_get: { tabs: [], blocks: [] } });
      await section(page, /^Dashboard/);
      await expect(page.locator(".dash-empty")).toBeVisible();
      await expect(page.locator(".home-keys")).toBeVisible();
      await shot(page, "d-dashboard-empty", size.name, scheme);
      await openApp(page, {
        ...RICH,
        agent_dashboard_get: {
          tabs: [
            { id: 1, name: "Notes", position: 0 },
            { id: 2, name: "Everything the agent keeps for you", position: 1 },
            { id: 3, name: "This week", position: 2 },
          ],
          blocks: [],
        },
      });
      await section(page, /^Dashboard/);
      await shot(page, "d-dashboard-tabs", size.name, scheme);

      // Specs adoption: a meeting open (its title, tabs and notes) on the Meetings mock.
      await page.goto("about:blank");
      await mockIpc(page, baseState());
      await openMeetings(page);
      await page.getByRole("navigation", { name: "Your meetings" }).getByRole("button").first().click();
      await expect(page.locator("#meeting-title")).toBeVisible();
      await shot(page, "m-meeting-open", size.name, scheme);
    });
  }
}

/* ---- The overlay window ------------------------------------------------------------------- */

type Ev = Record<string, unknown> & { type: string };

async function openOverlay(page: Page) {
  await page.goto("about:blank");
  await mockTauri(page, { get_keybinds: AGENT.get_keybinds }, "overlay");
  await page.goto("/overlay.html");
  await page.waitForFunction(() => {
    const w = window as unknown as { __mock: { listeners: Record<string, number[]> } };
    return (w.__mock.listeners.overlay ?? []).length > 0;
  });
}

async function fire(page: Page, ...evs: Ev[]) {
  await page.evaluate((list) => {
    const w = window as unknown as Record<string, unknown> & { __mock: { listeners: Record<string, number[]> } };
    for (const payload of list)
      for (const id of w.__mock.listeners.overlay ?? []) (w[`_${id}`] as (e: unknown) => void)?.({ event: "overlay", id: 0, payload });
  }, evs);
}

const SHOW: Ev = { type: "Show", placement: "centered" };
const OVERLAY_STATES: { name: string; evs: Ev[] }[] = [
  { name: "o01-loading", evs: [SHOW, { type: "Loading" }] },
  { name: "o02-listening", evs: [SHOW, { type: "Mode", label: "email" }] },
  { name: "o03-live", evs: [SHOW, { type: "Mode", label: "email" }, { type: "Live", done: "dear alex could we", partial: " meet on friday" }] },
  { name: "o04-context", evs: [SHOW, { type: "ContextStart" }, { type: "Context", text: "this note is for my landlord" }] },
  {
    name: "o05-draft",
    evs: [SHOW, { type: "DraftChunk", text: "Dear Ms Lee,\n\nCould we meet on Friday to talk about the project? " }, { type: "DraftDone" }],
  },
  { name: "o06-commenting", evs: [SHOW, { type: "DraftChunk", text: "Dear Ms Lee, could we meet on Friday?" }, { type: "DraftDone" }, { type: "Commenting", on: true }, { type: "CommentText", text: "shorter please" }] },
  { name: "o07-error", evs: [SHOW, { type: "Error", message: "Microphone not found" }] },
  { name: "o08-work-prompt", evs: [SHOW, { type: "WorkPrompt", feature: "agent" }] },
  { name: "o09-agent", evs: [SHOW, { type: "AgentStart" }, { type: "AgentText", text: "start a ten minute timer" }] },
  { name: "o10-agent-sent", evs: [SHOW, { type: "AgentStart" }, { type: "AgentText", text: "start a ten minute timer" }, { type: "AgentSent" }] },
  { name: "o11-agent-stopped", evs: [SHOW, { type: "AgentStopped", stopped: 2 }] },
];

for (const size of SIZES) {
  for (const scheme of SCHEMES) {
    test(`overlay ${size.name} ${scheme}`, async ({ page }) => {
      test.setTimeout(120_000);
      await page.setViewportSize({ width: size.width, height: size.height });
      await page.emulateMedia({ colorScheme: scheme });
      for (const s of OVERLAY_STATES) {
        await openOverlay(page);
        await fire(page, ...s.evs);
        await shot(page, s.name, size.name, scheme);
      }
    });
  }
}
