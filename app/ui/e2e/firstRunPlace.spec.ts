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

const PLAN = {
  folder: "C:\\Users\\you\\Whisper-models",
  models: ["parakeet", "gemma"].map((name) => ({ name, licence: "Apache-2.0", source_page: "https://example.invalid", bytes: 5_200_000_000, present: false })),
  left_bytes: 10_400_000_000, need_bytes: 11_000_000_000, free_bytes: 189_000_000_000, memory_enough: true, space_enough: true,
  download: { set: null, state: "idle", reason: null, done_bytes: 0, total_bytes: 0, speech_ready: false },
};

// The window opens 720 by 600: Continue stays bottom right, whatever the hint beside it says.
for (const step of ["microphone", "keybind"]) {
  test(`Continue stays bottom right on the ${step} step at the smallest window`, async ({ page }) => {
    await page.setViewportSize({ width: 720, height: 600 });
    await mockTauri(page, { get_app_settings: { onboarding_completed: false, selected_model: "", bindings: {}, debug_mode: false }, work_mode_get: false });
    await page.addInitScript((at) => localStorage.setItem("whisper.firstrun", JSON.stringify({ step: at, reached: at })), step);
    await page.goto("/");
    const box = async (name: string) => (await page.getByRole("button", { name, exact: true }).boundingBox())!;
    const next = await box("Continue");
    const back = await box("Back");
    const bar = (await page.locator(".fr-bar").boundingBox())!;
    expect(Math.abs(next.y + next.height / 2 - (back.y + back.height / 2))).toBeLessThan(4);
    expect(bar.x + bar.width - (next.x + next.width)).toBeLessThanOrEqual(30);
  });
}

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
      models_plan: PLAN,
    });
    await page.addInitScript(() => localStorage.setItem("whisper.firstrun", JSON.stringify({ step: "models", reached: "models" })));
    await page.goto("/");
    await expect(page.getByTestId("fr-place-pc")).toBeVisible();
    const tall = async (name: string) => (await page.getByRole("button", { name }).boundingBox())?.height ?? 0;
    // Every choice and the Download button are seen at once, without scrolling.
    const view = (await page.locator(".fr-body").boundingBox())!;
    const bottom = async (loc: ReturnType<typeof page.locator>) => {
      const box = (await loc.boundingBox())!;
      return box.y + box.height;
    };
    const all = [
      ...["pc", "server", "online"].map((place) => page.getByTestId(`fr-place-${place}`)),
      page.getByRole("button", { name: "Download 10.4 GB" }),
      page.getByRole("button", { name: "Decide later" }),
    ];
    await expect(all[3]).toBeVisible();
    for (const one of all) expect(await bottom(one)).toBeLessThanOrEqual(view.y + view.height);
    expect(await tall("Decide later")).toBeGreaterThanOrEqual(24);
    await page.getByRole("button", { name: "Decide later" }).click();
    expect(await tall("Use your own server or an online service for writing")).toBeGreaterThanOrEqual(24);
  });
}

// The setup pages at the size the window opens, light and dark, and at 150% text size, where Windows lays
// the same window out as 480 by 400: nothing is cut off, and whatever is below the edge has a scroll bar.
const WINDOWS = [
  { name: "light", viewport: { width: 720, height: 600 }, deviceScaleFactor: 1, colorScheme: "light" },
  { name: "dark", viewport: { width: 720, height: 600 }, deviceScaleFactor: 1, colorScheme: "dark" },
  { name: "150", viewport: { width: 480, height: 400 }, deviceScaleFactor: 1.5, colorScheme: "light" },
] as const;

const AGENT = {
  feature: "agent", choice: { ...builtin, source: "online", provider: "anthropic", api: "anthropic" }, sources: ["off", "online", "local_server"],
  state: "needs_key", has_key: false, key_from_env: false, not_tested: false, runs_on: { local: false, name: "Anthropic" },
};

// As the core's presets have it: the key field shows only for Anthropic's own address.
const ANTHROPIC = {
  id: "anthropic", name: "Anthropic", source: "online", api: "anthropic", base_url: "https://api.anthropic.com",
  text: true, speech: false, needs_key: true, can_list_models: true,
};

for (const { name, ...use } of WINDOWS) {
  test.describe(`setup in the ${name} window`, () => {
    test.use(use);
    for (const step of ["welcome", "models", "microphone", "keybind", "agent", "done"]) {
      test(`${step} has nothing cut off`, async ({ page }) => {
        await mockTauri(page, {
          get_app_settings: { onboarding_completed: false, selected_model: "", bindings: {}, debug_mode: false },
          work_mode_get: false,
          models_info: {
            models_dir: "C:\\Users\\you\\Whisper-models", speech_present: true, writer_present: false,
            speech_loaded: false, writer_loaded: false, ctx_size: null, need_bytes: null, used_bytes: null,
            budget_bytes: null, final_pass_present: true, meeting_speech_present: true,
          },
          get_ai_config: { features: [...CONFIG.features, AGENT], providers: [ANTHROPIC] },
          models_plan: PLAN,
          agent_key_present: false,
        });
        await page.addInitScript((at) => localStorage.setItem("whisper.firstrun", JSON.stringify({ step: at, reached: at })), step);
        await page.goto("/");
        const body = page.locator(".fr-body");
        await expect(body).toBeVisible();
        await page.waitForTimeout(700); // the step slides in
        if (process.env.SHOTS) await page.screenshot({ path: `${process.env.SHOTS}/${step}-${name}.png` });
        const view = page.viewportSize()!;
        // The first try's words keep a readable width beside, or above, their button.
        if (step === "done") {
          const words = (await page.locator(".fr-row-text", { hasText: "Try your first dictation" }).boundingBox())!;
          expect.soft(words.width, "width of the first try's words").toBeGreaterThanOrEqual(220);
        }
        // At the size the window opens, the key's Save button needs no scrolling either.
        if (step === "agent" && view.height === 600) {
          const save = (await page.getByRole("button", { name: "Save key" }).boundingBox())!;
          const area = (await body.boundingBox())!;
          expect.soft(save.y + save.height, "Save key, without scrolling").toBeLessThanOrEqual(area.y + area.height);
        }
        // The footer's buttons are whole and on screen.
        for (const button of await page.locator(".fr-bar button").all()) {
          const box = (await button.boundingBox())!;
          expect.soft(box.x, "footer button, left").toBeGreaterThanOrEqual(0);
          expect.soft(box.x + box.width, "footer button, right").toBeLessThanOrEqual(view.width);
          expect.soft(box.y + box.height, "footer button, bottom").toBeLessThanOrEqual(view.height);
        }
        const fits = await body.evaluate((e) => ({
          wide: e.scrollWidth - e.clientWidth,
          tall: e.scrollHeight - e.clientHeight,
          scrolls: ["auto", "scroll"].includes(getComputedStyle(e).overflowY),
          height: e.clientHeight,
        }));
        console.log(`${step} ${name}: body ${fits.height} high, ${fits.tall} px below, ${fits.wide} px wider`);
        expect.soft(fits.wide, "sideways overflow").toBeLessThanOrEqual(1);
        if (fits.tall > 1) expect.soft(fits.scrolls, "content below the edge has a scroll bar").toBe(true);
        // Every control can be brought wholly into the step's body.
        const area = (await body.boundingBox())!;
        for (const one of await body.locator("button:visible, input:visible, summary:visible").all()) {
          await one.scrollIntoViewIfNeeded();
          const box = (await one.boundingBox())!;
          expect.soft(box.y + box.height, await one.innerText()).toBeLessThanOrEqual(area.y + area.height + 2);
          expect.soft(box.y, await one.innerText()).toBeGreaterThanOrEqual(area.y - 2);
          expect.soft(box.x + box.width, await one.innerText()).toBeLessThanOrEqual(view.width);
        }
      });
    }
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
