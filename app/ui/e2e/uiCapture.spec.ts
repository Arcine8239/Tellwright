import { expect, test } from "@playwright/test";
import { mockTauri } from "./support/tauri";
import { openMenu } from "./support/menu";

// t6-19 (the orchestrator's UI capture on main 97b3cc0, screens 141 and 010).

test.describe("t6-19: first run, Microphone step at 1280 px", () => {
  test.use({ viewport: { width: 1280, height: 720 } });

  test("the hint keeps its width beside the dropdown, which stays at its own size", async ({ page }) => {
    await mockTauri(page, {
      get_app_settings: { onboarding_completed: false, selected_model: "", bindings: {}, debug_mode: false },
      get_windows_microphone_permission_status: {
        supported: true,
        overall_access: "allowed",
        device_access: "allowed",
        app_access: "allowed",
        desktop_app_access: "allowed",
      },
      get_available_microphones: [{ index: "0", name: "Desk microphone", is_default: true }],
      get_selected_microphone: "default",
    });
    await page.addInitScript(() =>
      localStorage.setItem("whisper.firstrun", JSON.stringify({ step: "microphone", reached: "microphone" })),
    );
    await page.goto("/");

    const hint = page.getByText("Tellwright follows the Windows default unless you pick one.");
    const select = page.getByRole("combobox", { name: "Microphone", exact: true });
    // The bug squeezed the hint to a word per line, or to nothing: measure it, don't wait for it.
    await expect(select).toBeVisible();
    await expect(hint).toBeAttached();

    const h = (await hint.boundingBox())!;
    const s = (await select.boundingBox())!;
    // Not one word per line: the sentence has room and fits on at most two lines.
    expect(h.width).toBeGreaterThan(200);
    expect(h.height).toBeLessThan(44);
    // The dropdown keeps its 300 px and sits beside the hint, never over it.
    expect(s.width).toBeLessThanOrEqual(301);
    expect(s.x).toBeGreaterThanOrEqual(h.x + h.width);
  });
});

test.describe("t6-19: About › View licences", () => {
  test("the licences page has its own title and opens with a plain description, not internal notes", async ({ page }) => {
    await mockTauri(page, { "plugin:app|version": "0.1.0" });
    await page.goto("/");
    await (await openMenu(page)).getByRole("button", { name: "Settings" }).click();
    await page.getByRole("navigation", { name: "Settings" }).getByRole("button", { name: "About" }).click();
    await expect(page.getByRole("heading", { level: 1 })).toHaveText("About");

    await page.getByRole("button", { name: "View licences" }).click();
    await expect(page.getByRole("heading", { level: 1 })).toHaveText("Open-source licences");
    const notices = page.getByRole("article", { name: "Open-source licences" });
    await expect(notices).toContainText("The same notices come with Tellwright");
    // t6-vf-213: the installed notices, which name the speech runtime.
    await expect(notices.getByRole("heading", { level: 2, name: "Software" })).toBeVisible();
    await expect(notices.getByRole("heading", { level: 3, name: /^sherpa-onnx \(/ })).toBeVisible();
    // t6-vf-215 / 219: no repo or room wording anywhere on the page.
    const text = await notices.innerText();
    for (const re of [/\broom\b/i, /\bt\d+\b/, /planner/i, /#\d+/, /P0-SCAFFOLD/, /scripts\//, /\.ps1\b/, /tests\/notices\.rs/]) {
      expect(text).not.toMatch(re);
    }

    await page.getByRole("button", { name: "Back to About" }).click();
    await expect(page.getByRole("heading", { level: 1 })).toHaveText("About");
  });
});
