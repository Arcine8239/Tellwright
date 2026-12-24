import { expect, test, type Page } from "@playwright/test";
import { mockTauri, type Responses } from "./support/tauri";
import { openMenu } from "./support/menu";

// Captures for Dictation FE's overhaul surfaces that the other capture specs don't reach: the overlay
// cropped to its own size, the call card, the AI models side panel, and the wording when a feature
// runs away from this PC. Light and dark at 1040×720 and 720×600. Capture only. Needs the merged
// tree (AI models page, first run, overlay). Skipped unless DESIGN_CAPTURE=1; DESIGN_OUT picks the folder.
test.skip(!process.env.DESIGN_CAPTURE, "set DESIGN_CAPTURE=1 to capture the design-pass screens");

const OUT = process.env.DESIGN_OUT ?? "test-results/design-overhaul";
const SIZES = [
  { name: "1040", width: 1040, height: 720 },
  { name: "720", width: 720, height: 600 },
] as const;
const SCHEMES = ["light", "dark"] as const;

const choice = (source: string, model = "", provider = "") => ({
  source,
  provider,
  api: "openai",
  base_url: "",
  model,
  gguf_path: null,
  context_tokens: null,
  price: null,
  allow_http: false,
});

/** get_ai_config with the agent online (the default) and `away` = feature → service name. */
function ai(away: Record<string, string> = {}, off: string[] = [], own = "") {
  // The ids the core sends (ai_config presets); `own` is a feature on the person's own server.
  const ids: Record<string, string> = { OpenAI: "openai", Groq: "groq", Anthropic: "anthropic" };
  const all: Record<string, string> = { agent: "Anthropic", ...away };
  return {
    features: ["live_speech", "final_speech", "writing", "rulesheet", "meeting_speech", "meeting_summary", "agent"].map((feature) => {
      const info = {
        feature,
        choice: {
          ...choice(off.includes(feature) ? "off" : all[feature] ? "online" : "builtin", "", ids[all[feature]] ?? ""),
          api: all[feature] === "Anthropic" ? "anthropic" : "openai",
        },
        sources: ["off", "builtin", "local_server", "online"],
        state: "ready",
        has_key: !!all[feature],
        key_from_env: false,
        not_tested: false,
        runs_on: all[feature] ? { local: false, name: all[feature] } : { local: true, name: "" },
      };
      if (feature !== own) return info;
      return {
        ...info,
        choice: { ...choice("local_server", "qwen3-8b", "custom"), base_url: "http://192.168.1.20:8000/v1", allow_http: true },
        has_key: false,
        runs_on: { local: false, name: "192.168.1.20:8000" },
      };
    }),
    providers: [
      { id: "openai", name: "OpenAI", source: "online", api: "openai", base_url: "https://api.openai.com/v1", text: true, speech: true, needs_key: true, can_list_models: true },
      { id: "groq", name: "Groq", source: "online", api: "openai", base_url: "https://api.groq.com/openai/v1", text: true, speech: true, needs_key: true, can_list_models: true },
      { id: "anthropic", name: "Anthropic", source: "online", api: "anthropic", base_url: "https://api.anthropic.com/v1", text: true, speech: false, needs_key: true, can_list_models: true },
      { id: "custom", name: "Another server", source: "local_server", api: "openai", base_url: "", text: true, speech: true, needs_key: false, can_list_models: true },
    ],
  };
}
const SPEECH_AWAY = { final_speech: "Groq", meeting_speech: "Groq" };
const ALL_AWAY = { ...SPEECH_AWAY, writing: "OpenAI", meeting_summary: "Anthropic" };

async function shot(page: Page, name: string, size: string, scheme: string) {
  await page.waitForTimeout(350);
  await page.screenshot({ animations: "disabled", path: `${OUT}/${name}-${size}-${scheme}.png` });
}

/* ---- The overlay --------------------------------------------------------------------------- */

type Ev = Record<string, unknown> & { type: string };
/** A take with a text box to write into, as the core shows it. "centered" means there is none. */
const SHOW: Ev = { type: "Show", placement: "over", rect: { x: 180, y: 120, width: 600, height: 80 } };
const NO_BOX: Ev = { type: "Show", placement: "centered" };
const APP = { id: "zoom", display: "Zoom" };
const MODE: Ev = { type: "Mode", label: "email" };
const TEXT = "Dear Alex,\n\nCould we meet on Friday to talk about the project?";
const DRAFT: Ev[] = [{ type: "DraftChunk", text: TEXT }, { type: "DraftDone" }];
const LONG = "so the plan for Friday is that we go through the draft together and then decide what still needs work. ".repeat(6);
const LEARNED: Ev = { type: "Learned", id: 7, text: "Oriven", heard: "Orivan", active: true, ask_after_paste: false };
const card = (id: string) => `[data-testid="${id}"]`;
/** `want` must be on screen, or the capture fails: a picture of the wrong state proves nothing. */
const OVERLAY: { name: string; evs: Ev[]; want: string; config?: unknown }[] = [
  { name: "ov01-line", evs: [SHOW, MODE], want: '.wo-capsule[data-shape="line"]' },
  { name: "ov02-line-online", evs: [SHOW, MODE], config: ai(SPEECH_AWAY), want: card("overlay-where") },
  { name: "ov03-live-words-off", evs: [SHOW, MODE], config: ai({}, ["live_speech"]), want: '.wo-capsule[data-shape="card"]' },
  { name: "ov04-draft", evs: [SHOW, MODE, ...DRAFT], want: card("overlay-draft") },
  { name: "ov05-error", evs: [SHOW, { type: "Error", message: "Microphone not found" }], want: "text=Microphone not found" },
  { name: "ov06-agent", evs: [SHOW, { type: "AgentStart" }, { type: "AgentText", text: "start a ten minute timer" }], want: card("overlay-agent") },
  // A call has no Show: the core raises the card by itself (vc-zoom5-bareshow-H1).
  { name: "ov07-call-ask", evs: [{ type: "CallPrompt", app: APP }], want: card("overlay-call-prompt") },
  { name: "ov08-call-ask-away", evs: [{ type: "CallPrompt", app: APP }], config: ai(ALL_AWAY), want: card("overlay-call-prompt") },
  { name: "ov09-call-started-auto-away", evs: [{ type: "CallStarted", app: APP, auto: true }], config: ai(ALL_AWAY), want: card("overlay-call-started") },
  { name: "ov10-call-failed", evs: [{ type: "CallFailed", app: APP, reason: "The microphone is in use by another app." }], want: card("overlay-call-failed") },
  { name: "ov11-first-words", evs: [SHOW, MODE, { type: "Live", done: "", partial: "Dear Alex" }], want: card("overlay-live") },
  { name: "ov12-long-text", evs: [SHOW, MODE, { type: "Live", done: LONG, partial: "and then" }], want: card("overlay-live") },
  { name: "ov13-writing", evs: [SHOW, MODE, { type: "Loading" }], want: ".wo-nib" },
  { name: "ov14-inserted", evs: [SHOW, MODE, ...DRAFT, { type: "Inserted", via: "pasted" }], want: ".wo-drop" },
  { name: "ov15-paste-failed", evs: [SHOW, MODE, ...DRAFT, { type: "Inserted", via: "clipboard" }], want: card("overlay-copied") },
  { name: "ov16-partly-typed", evs: [SHOW, MODE, ...DRAFT, { type: "Inserted", via: "partly_typed" }], want: card("overlay-partly-typed") },
  { name: "ov17-comment", evs: [SHOW, MODE, ...DRAFT, { type: "Commenting", on: true }, { type: "CommentText", text: "make it shorter" }], want: ".wo-comment" },
  { name: "ov18-learned", evs: [SHOW, MODE, LEARNED], want: card("overlay-learned") },
  { name: "ov19-no-text-box", evs: [NO_BOX, MODE, ...DRAFT], want: card("overlay-draft") },
];

async function overlayState(page: Page, s: (typeof OVERLAY)[number]) {
  await page.goto("about:blank");
  await mockTauri(page, { get_ai_config: s.config ?? ai() }, "overlay");
  await page.goto("/overlay.html");
  await page.waitForFunction(() => {
    const w = window as unknown as { __mock: { listeners: Record<string, number[]> } };
    return (w.__mock.listeners.overlay ?? []).length > 0;
  });
  await page.evaluate(async (list) => {
    const w = window as unknown as Record<string, unknown> & { __mock: { listeners: Record<string, number[]> } };
    for (const payload of list) {
      for (const id of w.__mock.listeners.overlay ?? []) (w[`_${id}`] as (e: unknown) => void)?.({ event: "overlay", id: 0, payload });
      // Each event is drawn before the next, as from the core: the drop copies the card that is on screen.
      await new Promise((done) => setTimeout(done, 40));
    }
  }, s.evs);
  // The core sends mic levels while it listens; without them the line lies still.
  await page.evaluate(() => {
    const w = window as unknown as Record<string, unknown> & { __mock: { listeners: Record<string, number[]> } };
    const levels = Array.from({ length: 14 }, (_, i) => 0.25 + 0.55 * Math.abs(Math.sin(i * 1.7)));
    for (const id of w.__mock.listeners["mic-level"] ?? []) (w[`_${id}`] as (e: unknown) => void)?.({ event: "mic-level", id: 0, payload: levels });
  });
  await expect(page.locator(s.want).first()).toBeVisible();
}

for (const size of SIZES) {
  for (const scheme of SCHEMES) {
    test(`overhaul overlay ${size.name} ${scheme}`, async ({ page }) => {
      test.setTimeout(150_000);
      await page.setViewportSize({ width: size.width, height: size.height });
      await page.emulateMedia({ colorScheme: scheme });
      for (const s of OVERLAY) {
        await overlayState(page, s);
        await shot(page, s.name, size.name, scheme);
        // At its own size: only the overlay's stack, one screen pixel per CSS pixel.
        await page.locator(".wo-stack").screenshot({ animations: "disabled", path: `${OUT}/${s.name}-own-${size.name}-${scheme}.png` });
      }
    });
  }
}

/* ---- The app window ------------------------------------------------------------------------ */

const APP_BASE: Responses = {
  work_mode_get: true,
  "plugin:app|version": "0.4.0",
  get_available_microphones: [{ index: "0", name: "Desk microphone", is_default: true }],
  get_selected_microphone: "default",
};

async function openAiModels(page: Page, config: unknown) {
  await page.goto("about:blank");
  await mockTauri(page, { ...APP_BASE, get_ai_config: config, list_ai_models: ["whisper-large-v3", "gpt-5-mini"] });
  await page.goto("/");
  const nav = await openMenu(page);
  await nav.getByRole("button", { name: "Settings" }).click();
  await page.getByRole("navigation", { name: "Settings" }).getByRole("button", { name: "AI models", exact: true }).click();
  await expect(page.getByTestId("ai-row-final_speech")).toBeVisible();
}

const FIRST_RUN: Responses = {
  get_app_settings: { onboarding_completed: false, selected_model: "", bindings: {}, debug_mode: false },
  get_windows_microphone_permission_status: { supported: true, overall_access: "allowed", device_access: "allowed", app_access: "allowed", desktop_app_access: "allowed" },
  get_available_microphones: APP_BASE.get_available_microphones,
  get_selected_microphone: "default",
  get_keybinds: [{ action: "dictation", binding: "ctrl+alt+d" }],
  work_mode_get: false,
  models_info: { models_dir: "C:\\Users\\you\\Whisper-models", speech_present: true, writer_present: true, speech_loaded: false, writer_loaded: false, ctx_size: null, need_bytes: null, used_bytes: null, budget_bytes: null, final_pass_present: true, meeting_speech_present: true },
  agent_key_present: true,
};

for (const size of SIZES) {
  for (const scheme of SCHEMES) {
    test(`overhaul app ${size.name} ${scheme}`, async ({ page }) => {
      test.setTimeout(150_000);
      await page.setViewportSize({ width: size.width, height: size.height });
      await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });

      await openAiModels(page, ai(ALL_AWAY, [], "rulesheet"));
      await shot(page, "ai01-page-online", size.name, scheme);
      for (const [n, feature] of [["ai02", "final_speech"], ["ai03", "writing"], ["ai04", "agent"], ["ai05", "rulesheet"]] as const) {
        await openAiModels(page, ai(ALL_AWAY, [], "rulesheet"));
        await page.getByTestId(`ai-row-${feature}`).getByRole("button").first().click();
        await shot(page, `${n}-panel-${feature}`, size.name, scheme);
      }

      for (const step of ["welcome", "models", "done"]) {
        await page.goto("about:blank");
        await mockTauri(page, { ...FIRST_RUN, get_ai_config: ai(ALL_AWAY) });
        await page.addInitScript((s) => localStorage.setItem("whisper.firstrun", JSON.stringify({ step: s, reached: s })), step);
        await page.goto("/");
        await expect(page.locator("[class*='fr-']").first()).toBeVisible();
        await shot(page, `fr-away-${step}`, size.name, scheme);
      }
    });
  }
}
