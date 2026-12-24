import { expect, test, type Page } from "@playwright/test";
import { mockTauri } from "./support/tauri";
import { richMeetings } from "./support/richMeetings";
import { answerChats, RICH } from "./support/richSample";
import { goSection, menuPill } from "./support/menu";

// The "One line" shell for the look review: sidebar, settings in two panes, AI models, the command
// bar and work mode, light and dark at 1040×720 and 720×600, with full sample data. Capture only.
// Skipped unless SHELL_CAPTURE=1; SHELL_OUT picks the folder.
test.skip(!process.env.SHELL_CAPTURE, "set SHELL_CAPTURE=1 to capture the shell");

const OUT = process.env.SHELL_OUT ?? "test-results/shell";

const meetings = richMeetings().meetings;

const choice = (source: string, model = "", provider = "") => ({
  source,
  provider,
  api: "openai",
  base_url: source === "local_server" ? "http://localhost:11434/v1" : "",
  model,
  gguf_path: null,
  context_tokens: null,
  price: null,
  allow_http: false,
});
const feature = (name: string, c = choice("builtin"), runs = { local: true, name: "" }, state = "ready") => ({
  feature: name,
  choice: c,
  state,
  has_key: c.source === "online",
  key_from_env: false,
  runs_on: runs,
});
const ai = {
  features: [
    feature("live_speech"),
    feature("final_speech"),
    feature("writing"),
    feature("rulesheet"),
    feature("meeting_speech"),
    feature("meeting_summary", choice("local_server", "llama3.1:8b", "ollama"), { local: true, name: "Ollama" }),
    feature("agent", choice("online", "", "anthropic"), { local: false, name: "Anthropic" }),
  ],
  providers: [],
};

const responses = {
  ...RICH,
  meeting_list: meetings,
  text_search: [
    { meeting_id: 1, title: "Payments retry review", started_at: "2026-12-22T10:00:00Z", field: "summary", snippet: "…the retry limit stays at three until the next release…" },
    { meeting_id: 1, title: "Payments retry review", started_at: "2026-12-22T10:00:00Z", field: "transcript", snippet: "…if the card is declined we retry once, then email…" },
  ],
  get_ai_config: ai,
  work_mode_get: true,
  "plugin:app|version": "0.4.0",
  get_available_microphones: [{ index: "0", name: "Desk microphone", is_default: true }],
  get_selected_microphone: "default",
  get_available_output_devices: [{ index: "0", name: "Speakers", is_default: true }],
};

const nav = goSection;
const settingsPage = async (page: Page, name: string) => {
  await nav(page, "Settings");
  await page.getByRole("navigation", { name: "Settings" }).getByRole("button", { name, exact: true }).click();
};

const SCREENS: { name: string; go: (page: Page) => Promise<void> }[] = [
  { name: "s01-general", go: (p) => settingsPage(p, "General") },
  { name: "s02-ai-models", go: (p) => settingsPage(p, "AI models") },
  { name: "s04-about", go: (p) => settingsPage(p, "About") },
  {
    name: "s05-settings-search",
    go: async (p) => {
      await nav(p, "Settings");
      await p.getByRole("searchbox").fill("micro");
    },
  },
  {
    name: "s06-command-bar",
    go: async (p) => {
      await nav(p, "Dashboard");
      await p.keyboard.press("Control+k");
      await expect(p.getByRole("combobox")).toBeFocused();
    },
  },
  {
    name: "s07-command-bar-meetings",
    go: async (p) => {
      await nav(p, "Dashboard");
      await p.keyboard.press("Control+k");
      await p.getByRole("combobox").fill("re");
    },
  },
  { name: "s08-dictation", go: (p) => nav(p, "Dictation") },
];

for (const [size, width, height] of [["1040", 1040, 720], ["720", 720, 600]] as const) {
  for (const scheme of ["light", "dark"] as const) {
    test(`shell ${size} ${scheme}`, async ({ page }) => {
      test.setTimeout(120_000);
      await page.setViewportSize({ width, height });
      await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
      await mockTauri(page, responses);
      await answerChats(page);
      for (const screen of SCREENS) {
        await page.goto("/");
        await expect(menuPill(page)).toBeVisible();
        await screen.go(page);
        await page.waitForTimeout(350);
        await page.screenshot({ path: `${OUT}/${screen.name}-${size}-${scheme}.png` });
      }
    });
  }
}
