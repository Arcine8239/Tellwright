import { answerChats, RICH_ASK, RICH_THREADS } from "./support/richSample";
import { expect, test, type Page } from "@playwright/test";
import { emit, mockTauri, type Responses } from "./support/tauri";
import { goSection } from "./support/menu";

// Fresh-eyes design pass (punch list item 9): the screens no design pass had reviewed.
// First run, the agent icon and its wheel, the agent's error states, and long text outside Meetings.
// Light and dark, at 1040×720 and 720×600, into DESIGN_OUT (default test-results/design-fresh).
// Capture only: each case asserts only that its state rendered. Skipped unless DESIGN_CAPTURE=1.
test.skip(!process.env.DESIGN_CAPTURE, "set DESIGN_CAPTURE=1 to capture the design-pass screens");
// No GPU for these headless captures: the GPU path can crash under load.
test.use({ launchOptions: { args: ["--disable-gpu"] } });

const SIZES = [
  { name: "1040", width: 1040, height: 720 },
  { name: "720", width: 720, height: 600 },
] as const;
const SCHEMES = ["light", "dark"] as const;
const OUT = process.env.DESIGN_OUT ?? "test-results/design-fresh";

async function shot(page: Page, name: string, size: string, scheme: string, fullPage = true) {
  await page.waitForTimeout(400);
  await page.screenshot({ animations: "disabled", path: `${OUT}/${name}-${size}-${scheme}.png`, fullPage });
}

const LONG_MIC = "Microphone Array (Realtek(R) Audio) with Intel Smart Sound Technology for Digital Microphones";
const MIC_OK = {
  supported: true,
  overall_access: "allowed",
  device_access: "allowed",
  app_access: "allowed",
  desktop_app_access: "allowed",
};
const MIC_DENIED = { ...MIC_OK, overall_access: "denied", app_access: "denied", desktop_app_access: "denied" };

const firstRunBase = (over: Responses = {}): Responses => ({
  get_app_settings: { onboarding_completed: false, selected_model: "", bindings: {}, debug_mode: false },
  get_windows_microphone_permission_status: MIC_OK,
  get_available_microphones: [
    { index: "0", name: "Desk microphone", is_default: true },
    { index: "1", name: LONG_MIC, is_default: false },
  ],
  get_selected_microphone: "default",
  get_keybinds: [
    { action: "dictation", binding: "ctrl+alt+d" },
    { action: "meeting", binding: "ctrl+alt+shift+m" },
  ],
  work_mode_get: false,
  models_info: {
    models_dir: "C:\\Users\\you\\Whisper-models",
    speech_present: true,
    writer_present: false,
    speech_loaded: false,
    writer_loaded: false,
    ctx_size: null,
    need_bytes: null,
    used_bytes: null,
    budget_bytes: null,
    final_pass_present: true,
    meeting_speech_present: true,
  },
  agent_key_present: false,
  ...over,
});

type FirstRunCase = { name: string; step: string; responses?: Responses; then?: (p: Page) => Promise<void> };
const FIRST_RUN: FirstRunCase[] = [
  { name: "fr01-welcome", step: "welcome" },
  { name: "fr02-microphone", step: "microphone" },
  { name: "fr03-microphone-denied", step: "microphone", responses: { get_windows_microphone_permission_status: MIC_DENIED } },
  { name: "fr04-microphone-none", step: "microphone", responses: { get_available_microphones: [] } },
  {
    name: "fr05-microphone-long-name",
    step: "microphone",
    responses: { get_selected_microphone: LONG_MIC, get_available_microphones: [{ index: "1", name: LONG_MIC, is_default: true }] },
  },
  { name: "fr06-keybind", step: "keybind" },
  { name: "fr07-hey", step: "hey" },
  { name: "fr08-workmode", step: "workMode" },
  {
    name: "fr09-workmode-loading",
    step: "workMode",
    then: (p) => emit(p, "work-mode", { state: "Loading", cause: "Manual", error: null }),
  },
  {
    name: "fr10-workmode-failed",
    step: "workMode",
    then: async (p) => {
      await emit(p, "work-mode", { state: "Loading", cause: "Manual", error: null });
      await emit(p, "work-mode", {
        state: "Off",
        cause: "Manual",
        error: "The dictation model couldn't start: not enough free memory (needs 2.1 GB, 1.4 GB free).",
      });
    },
  },
  { name: "fr11-models", step: "models" },
  { name: "fr12-models-unknown", step: "models", responses: { models_info: { __error: "core not ready" } } },
  { name: "fr13-agent", step: "agent" },
  { name: "fr14-done", step: "done" },
  {
    name: "fr15-done-listening",
    step: "done",
    then: async (p) => {
      await emit(p, "overlay", { type: "Show", centered: false });
      await emit(p, "overlay", { type: "Live", done: "Can we move the meeting to Thursday", partial: "" });
    },
  },
  {
    name: "fr16-done-draft",
    step: "done",
    then: async (p) => {
      await emit(p, "overlay", { type: "Show", centered: false });
      await emit(p, "overlay", { type: "Loading" });
      await emit(p, "overlay", { type: "DraftDone" });
    },
  },
  {
    name: "fr17-done-error",
    step: "done",
    then: async (p) => {
      await emit(p, "overlay", { type: "Show", centered: false });
      await emit(p, "overlay", { type: "Show", centered: true });
      await emit(p, "overlay", { type: "Error", message: "mic_permission" });
    },
  },
  {
    name: "fr18-done-inserted",
    step: "done",
    then: async (p) => {
      await emit(p, "overlay", { type: "Show", centered: false });
      await emit(p, "overlay", { type: "Inserted", via: "typed" });
    },
  },
];

for (const size of SIZES) {
  for (const scheme of SCHEMES) {
    test(`first run ${size.name} ${scheme}`, async ({ page }) => {
      test.setTimeout(180_000);
      await page.setViewportSize({ width: size.width, height: size.height });
      await page.emulateMedia({ colorScheme: scheme });
      for (const c of FIRST_RUN) {
        await page.goto("about:blank");
        await mockTauri(page, firstRunBase(c.responses));
        await page.addInitScript(
          (step) => localStorage.setItem("whisper.firstrun", JSON.stringify({ step, reached: step })),
          c.step,
        );
        await page.goto("/");
        await expect(page.locator(".fr-body, [class*='fr-']").first()).toBeVisible();
        await c.then?.(page);
        await shot(page, c.name, size.name, scheme);
      }
    });
  }
}

// ---------- the agent icon window: a transparent window over the desktop ----------

const ICON = "/agent-icon.html";
const BACKDROPS = { light: "#e9edf1", dark: "#1b1f24" } as const;
type IconCase = { name: string; state: unknown; read?: unknown; then?: (p: Page) => Promise<void> };
const ICON_CASES: IconCase[] = [
  { name: "ai01-idle", state: { state: "idle", badge: 0, detail: null } },
  { name: "ai02-busy", state: { state: "busy", badge: 0, detail: null } },
  { name: "ai03-waiting", state: { state: "waiting", badge: 2, detail: null } },
  { name: "ai04-waiting-many", state: { state: "waiting", badge: 14, detail: null } },
  { name: "ai05-error", state: { state: "error", badge: 0, detail: "BrowserOS isn't reachable. Open BrowserOS, then try again." } },
  { name: "ai06-unreachable", state: { __error: "sidecar not running" } },
  {
    name: "ai07-wheel",
    state: { state: "idle", badge: 0, detail: null },
    then: async (p) => {
      await p.getByRole("button", { name: /^Agent/ }).click();
      await expect(p.getByRole("dialog", { name: "Agent actions" })).toBeVisible();
    },
  },
  {
    name: "ai08-wheel-keyboard",
    state: { state: "waiting", badge: 3, detail: null },
    then: async (p) => {
      await p.getByRole("button", { name: /^Agent/ }).focus();
      await p.keyboard.press("Enter");
      await p.keyboard.press("ArrowDown");
    },
  },
  {
    name: "ai09-wheel-error",
    state: { state: "error", badge: 0, detail: "Node not found" },
    then: async (p) => {
      await p.getByRole("button", { name: /^Agent/ }).click();
    },
  },
  {
    name: "ai10-quick-running",
    state: { state: "busy", badge: 0, detail: null },
    read: {
      running: [
        { job: "j1", thread: "t1", title: "Compare three monitors for the desk", step: "Reading prices on the third page", waiting: false },
        { job: "j2", thread: "t2", title: "Van booking for June", step: null, waiting: false },
      ],
      recent: [
        { thread: "t3", title: "Email the table to Sam", status: "needs_you", at: "2026-12-24T13:00:00Z" },
        { thread: "t4", title: "Find the February invoice", status: "done", at: "2026-12-24T10:20:00Z" },
        { thread: "t5", title: "Order the cable", status: "failed", at: "2026-12-23T18:00:00Z" },
      ],
      waiting: 1,
    },
    then: async (p) => {
      await p.getByRole("button", { name: /^Agent/ }).click();
      await expect(p.getByRole("dialog", { name: "Agent actions" })).toContainText("Reading prices");
    },
  },
];

for (const scheme of SCHEMES) {
  test(`agent icon ${scheme}`, async ({ page }) => {
    test.setTimeout(120_000);
    await page.setViewportSize({ width: 420, height: 600 });
    await page.emulateMedia({ colorScheme: scheme });
    for (const c of ICON_CASES) {
      await page.goto("about:blank");
      await mockTauri(
        page,
        { agent_state: c.state, agent_quick_read: c.read ?? { running: [], recent: [], waiting: 0 }, agent_dashboard_get: { tabs: [{ id: 3, name: "Notes", position: 0 }], blocks: [] } },
        "agent-icon",
      );
      await page.goto(ICON);
      await page.addStyleTag({ content: `html { background: ${BACKDROPS[scheme]} !important; }` });
      await c.then?.(page);
      await shot(page, c.name, "420", scheme, false);
    }
  });
}

// ---------- the agent page's error states and long text ----------

const LONG_JOB =
  "Find every email from the garden about the deliveries next month, work out which booking slips still need signing, and draft a reply to each driver that lists the forms I've already sent and asks what's still missing";
const LONG_DETAIL =
  "BrowserOS isn't reachable at http://127.0.0.1:9100. It may have closed, or another app may be using that port. Open BrowserOS, then turn work mode off and on again.";

type AgentCase = { name: string; responses: Responses; tab?: string };

// The shared rich chats: the newest holds a table and one waiting on a yes (answerChats fills them).
const CHAT_CASE: AgentCase = {
  name: "ag06-chat",
  tab: "Chat",
  responses: {
    agent_state: { state: "waiting", badge: 1, detail: null },
    agent_threads_list: RICH_THREADS,
    agent_requests_list: [RICH_ASK],
  },
};
const AGENT_CASES: AgentCase[] = [
  CHAT_CASE,
  { name: "ag01-error", responses: { agent_state: { state: "error", badge: 0, detail: LONG_DETAIL } } },
  { name: "ag02-unreachable", responses: { agent_state: { __error: "sidecar not running" } } },
  { name: "ag03-off", responses: { agent_state: { state: "off", badge: 0, detail: null } } },
  {
    name: "ag04-lists-fail",
    responses: {
      agent_state: { state: "idle", badge: 0, detail: null },
      agent_requests_list: { __error: "database is locked" },
      agent_jobs_list: { __error: "database is locked" },
    },
  },
  {
    name: "ag05-long-job",
    responses: {
      agent_state: { state: "busy", badge: 0, detail: null },
      agent_jobs_list: {
        schedules: [],
        missed: [],
        spent_today_usd: 0.42,
        spend_cap_usd: 5,
        spent_usd: 0.42,
        jobs: [
        {
          id: "J1",
          text: LONG_JOB,
          status: "error",
          headline: `The booking site kept signing me out. ${"It asked for a new code every time. ".repeat(4)}`,
          created_at: new Date(Date.now() - 3_600_000).toISOString(),
          due_at: null,
          late: false,
          cost_usd: 0.42,
          seen: false,
          source: "voice",
          models: ["claude-haiku-5-5"],
          started_at: new Date(Date.now() - 3_600_000).toISOString(),
          ended_at: new Date(Date.now() - 3_000_000).toISOString(),
          input_tokens: 48_000,
          output_tokens: 3_100,
          seen_at: null,
        },
        ],
      },
    },
  },
];

for (const size of SIZES) {
  for (const scheme of SCHEMES) {
    test(`agent page ${size.name} ${scheme}`, async ({ page }) => {
      test.setTimeout(120_000);
      await page.setViewportSize({ width: size.width, height: size.height });
      await page.emulateMedia({ colorScheme: scheme });
      for (const c of AGENT_CASES) {
        await page.goto("about:blank");
        await mockTauri(page, c.responses);
        await answerChats(page);
        await page.goto("/");
        await goSection(page, "Agent");
        await expect(page.getByTestId("route-agent")).toBeVisible();
        if (c.tab) await page.getByRole("tab", { name: c.tab }).click();
        await shot(page, c.name, size.name, scheme);
      }
    });
  }
}

// ---------- long text outside Meetings: dashboard blocks, Your words, notices ----------

// At the block schema's limits (blocks/schema): a title holds 80, a label or option 60.
const LONG_TITLE = "Everything to sort out before the end of June, listed by plot and by finish day";
const LONG_LABEL = "Who should get the reply, if not the driver who wrote to me";
const LONG_ITEM = "Email Ms Okonkwo-Fitzgerald about the community garden watering-roster change and attach the van's delivery form";
const UNBROKEN = "https://bookings.garden.example/deliveries/2026/round-4/greenhouse/order-07/confirmation?draft=true";
const LONG_ROWS = [
  { id: 20, tab: 9, block_type: "list", fields: { title: LONG_TITLE, items: [LONG_ITEM, UNBROKEN, "Milk"] } },
  {
    id: 21,
    tab: 9,
    block_type: "notes_table",
    fields: { title: LONG_TITLE, columns: ["What, in full, with every detail written out, word for word", "When"], rows: [[LONG_ITEM, "Thursday the 11th, after the van"], [UNBROKEN, "—"]] },
  },
  { id: 22, tab: 9, block_type: "timer", fields: { label: LONG_LABEL, seconds: 5400, started_at: new Date(Date.now() - 65_000).toISOString() } },
  {
    id: 23,
    tab: 9,
    block_type: "form",
    fields: {
      title: LONG_TITLE,
      fields: [
        { key: "who", label: LONG_LABEL, kind: "text", required: true },
        { key: "topic", label: "Topic", kind: "select", options: [LONG_LABEL, "Roster"] },
      ],
      submit_job: `Draft a reply to {who} about {topic}. ${LONG_ITEM}`,
    },
  },
].map((r) => ({ ...r, pinned: false, origin: "agent", user_edited: false }));
const LONG_TABS = [
  { id: 9, name: "June deadlines and everything to do with the plot", position: 0 },
  { id: 8, name: "Home", position: 1 },
];
const LONG_WORDS = [
  {
    id: 1,
    text: "Okonkwo-Fitzgerald-Montgomery-Smythe",
    heard: ["okonkwo fitzgerald", "ok on quo fits gerald", "okonkwo fits gerald montgomery smith", "oh conquer fitzgerald"],
    pending: ["ok on quo fits gerald"],
    off: [],
    kind: "replacement",
    source: "draft",
    state: "active",
    pinned: true,
    hits: 1234,
    created: "2026-11-28T10:00:00Z",
    last_used: "2026-11-30T09:00:00Z",
  },
  { id: 2, text: "pneumonoultramicroscopicsilicovolcanoconiosis", heard: [], pending: [], off: [], kind: "replacement", source: "manual", state: "suggested", pinned: false, hits: 0, created: "2026-11-28T10:00:00Z", last_used: null },
];
const LONG_NOTICES = [
  {
    code: "ModelLoadFailed",
    level: "error",
    source: "model",
    detail:
      "Failed to load C:\\Users\\you\\AppData\\Local\\Whisper\\models\\" +
      "very-long-model-folder-name-".repeat(3) +
      "q4_k_m.gguf: the file is shorter than its header says (truncated download?)",
  },
  { code: "PasteBlockedElevated", level: "warning", source: "dictation", detail: null },
];

for (const size of SIZES) {
  for (const scheme of SCHEMES) {
    test(`long text ${size.name} ${scheme}`, async ({ page }) => {
      test.setTimeout(120_000);
      await page.setViewportSize({ width: size.width, height: size.height });
      await page.emulateMedia({ colorScheme: scheme });

      await mockTauri(page, { agent_state: { state: "idle", badge: 0, detail: null }, agent_dashboard_apply: null });
      // As designCapture.spec.ts: the read without a tab is the tab list alone.
      await page.addInitScript(
        ({ tabs, blocks }) => {
          const w = window as unknown as Record<string, any>;
          const invoke = w.__TAURI_INTERNALS__.invoke;
          w.__TAURI_INTERNALS__.invoke = async (cmd: string, args: any = {}) =>
            cmd === "agent_dashboard_get"
              ? { tabs, blocks: args.tab == null ? [] : blocks.filter((b: any) => b.tab === args.tab) }
              : invoke(cmd, args);
        },
        { tabs: LONG_TABS, blocks: LONG_ROWS },
      );
      await page.goto("/");
      await goSection(page, "Dashboard");
      await expect(page.locator('[data-block-id="20"]')).toBeVisible();
      await shot(page, "lt01-dashboard", size.name, scheme);

      await page.goto("about:blank");
      await mockTauri(page, { words_learning_get: { from_drafts: true, after_paste: null }, words_list: LONG_WORDS });
      await page.goto("/");
      await goSection(page, "Dictation");
      await page.getByRole("button", { name: "Your words" }).click();
      await expect(page.getByRole("heading", { level: 1 })).toHaveText("Your words");
      await shot(page, "lt02-words", size.name, scheme);
      await page.getByRole("radio", { name: "To review" }).click();
      await shot(page, "lt03-words-review", size.name, scheme);

      await page.goto("about:blank");
      await mockTauri(page, { get_active_notices: [] });
      await page.goto("/");
      await emit(page, "notices-changed", { notices: LONG_NOTICES, raised: LONG_NOTICES[0] });
      await shot(page, "lt04-notice-toast", size.name, scheme, false);
    });
  }
}
