import { expect, test } from "@playwright/test";
import { mockTauri } from "./support/tauri";
import { openMenu } from "./support/menu";

// "Where it runs" is four tiles, two by two. Only a browser lays them out, so it is measured here.

const CONFIG = {
  features: [
    {
      feature: "rulesheet",
      choice: { source: "builtin", provider: "", api: "openai", base_url: "", model: "", gguf_path: null, context_tokens: null, price: null, allow_http: false },
      sources: ["off", "builtin", "local_server", "online"],
      state: "ready",
      has_key: false,
      key_from_env: false,
      not_tested: false,
      runs_on: { local: true, name: "" },
    },
  ],
  providers: [],
};

for (const [width, height] of [[1040, 720], [720, 600]]) {
  test(`Where it runs is two rows of two at ${width}`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    await mockTauri(page, { work_mode_get: true, "plugin:app|version": "0.4.0", get_ai_config: CONFIG });
    await page.goto("/");
    const nav = await openMenu(page);
    await nav.getByRole("button", { name: "Settings" }).click();
    await page.getByRole("navigation", { name: "Settings" }).getByRole("button", { name: "AI models", exact: true }).click();
    await page.getByTestId("ai-row-rulesheet").getByRole("button").first().click();
    const tiles = page.getByRole("radiogroup", { name: "Where it runs" }).getByRole("radio");
    await expect(tiles).toHaveCount(4);
    const [off, onPc, server, online] = await tiles.evaluateAll((els) =>
      els.map((e) => {
        const r = e.getBoundingClientRect();
        return { x: Math.round(r.x), y: Math.round(r.y) };
      }),
    );
    await page.screenshot({ path: `${process.env.DESIGN_OUT ?? "test-results"}/ai-runs-${width}.png` });
    expect(onPc.y).toBe(off.y);
    expect(onPc.x).toBeGreaterThan(off.x);
    expect(server).toEqual({ x: off.x, y: server.y });
    expect(server.y).toBeGreaterThan(off.y);
    expect(online).toEqual({ x: onPc.x, y: server.y });
  });
}
