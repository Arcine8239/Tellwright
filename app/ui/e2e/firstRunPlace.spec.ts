import { expect, test } from "@playwright/test";
import { mockTauri } from "./support/tauri";
import { goSettingsPage } from "./support/menu";

// The models step scrolls when the three places don't fit. Only a browser lays it out, so the two
// quiet buttons under them are measured here: a squashed one is there for a unit test and unseen.
const builtin = { source: "builtin", provider: "", api: "openai", base_url: "", model: "", gguf_path: null, context_tokens: null, price: null, allow_http: false };
const CONFIG = {
  features: ["writing", "rulesheet", "meeting_summary"].map((feature) => ({
    feature, choice: builtin, sources: ["builtin", "local_server", "online"], state: "not_available",
    has_key: false, key_from_env: false, not_tested: false, runs_on: { local: true, name: "" },
  })),
  providers: [],
};

for (const [width, height] of [[1040, 720], [720, 600]] as const) {
  test(`Decide later and the way back are full buttons at ${width}`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    await mockTauri(page, {
      get_app_settings: { onboarding_completed: false, selected_model: "", bindings: {}, debug_mode: false },
      work_mode_get: false,
      models_info: {
        models_dir: "C:\\Users\\you\\Whisper-models", speech_present: true, writer_present: false,
        speech_loaded: false, writer_loaded: false, ctx_size: null, need_bytes: null, used_bytes: null,
        budget_bytes: null, final_pass_present: true, meeting_speech_present: true,
      },
      get_ai_config: CONFIG,
    });
    await page.addInitScript(() => localStorage.setItem("whisper.firstrun", JSON.stringify({ step: "models", reached: "models" })));
    await page.goto("/");
    await expect(page.getByTestId("fr-place-pc")).toBeVisible();
    const tall = async (name: string) => (await page.getByRole("button", { name }).boundingBox())?.height ?? 0;
    // The places are seen at once, without scrolling: all three rows at both sizes, and "Decide later"
    // at the normal one.
    const view = (await page.locator(".fr-body").boundingBox())!;
    const bottom = async (loc: ReturnType<typeof page.locator>) => {
      const box = (await loc.boundingBox())!;
      return box.y + box.height;
    };
    for (const place of ["pc", "server", "online"]) {
      expect(await bottom(page.getByTestId(`fr-place-${place}`))).toBeLessThanOrEqual(view.y + view.height);
    }
    if (width === 1040) expect(await bottom(page.getByRole("button", { name: "Decide later" }))).toBeLessThanOrEqual(view.y + view.height);
    expect(await tall("Decide later")).toBeGreaterThanOrEqual(24);
    await page.getByRole("button", { name: "Decide later" }).click();
    expect(await tall("Use your own server or an online service for writing")).toBeGreaterThanOrEqual(24);
  });
}

// A row with nothing to change keeps the button's column, so every row's columns line up.
test("AI models rows line up with and without a Change button", async ({ page }) => {
  await page.setViewportSize({ width: 1040, height: 720 });
  const row = (feature: string, sources: string[]) => ({
    feature, choice: builtin, sources, state: "ready", has_key: false, key_from_env: false, not_tested: false, runs_on: { local: true, name: "" },
  });
  await mockTauri(page, {
    work_mode_get: false,
    get_ai_config: { features: [row("final_speech", ["builtin"]), row("writing", ["builtin", "online"])], providers: [] },
  });
  await page.goto("/");
  await goSettingsPage(page, "AI models");
  const column = async (feature: string) => (await page.getByTestId(`ai-row-${feature}`).locator(".ai-where").boundingBox())!.x;
  expect(await column("final_speech")).toBe(await column("writing"));
});
