import { expect, test, type Locator, type Page } from "@playwright/test";
import { mockTauri, type Responses } from "./support/tauri";
import { DICTATION } from "./support/designFixtures";
import { goSection, goSettingsPage, menuPill } from "./support/menu";

// d250: before and after captures of the controls the non-text contrast audit moved
// (cl-sweep-nontext-contrast.md): the segmented control, the first-run step rail and the scrollbar,
// light and dark. Capture only: it asserts that each control rendered, nothing more.
// Skipped unless NT_CAPTURE=1, so it never joins the normal suite. NT_OUT picks the folder
// (default test-results/nt-contrast); name it before/ or after/ per run.
test.skip(!process.env.NT_CAPTURE, "set NT_CAPTURE=1 to capture the contrast controls");

const SCHEMES = ["light", "dark"] as const;

async function shot(target: Locator | null, page: Page, name: string, scheme: string) {
  await page.waitForTimeout(400);
  const path = `${process.env.NT_OUT ?? "test-results/nt-contrast"}/${name}-${scheme}.png`;
  if (target) await target.screenshot({ path });
  else await page.screenshot({ path });
}

async function openApp(page: Page, responses: Responses) {
  await page.goto("about:blank");
  await mockTauri(page, responses);
  await page.goto("/");
  await expect(menuPill(page)).toBeVisible();
}

for (const scheme of SCHEMES) {
  test.describe(scheme, () => {
    test.use({ viewport: { width: 720, height: 600 } });

    test("segmented control: Dictation > Your words", async ({ page }) => {
      await page.emulateMedia({ colorScheme: scheme });
      await openApp(page, DICTATION);
      await goSection(page, "Dictation");
      const sub = page.getByRole("navigation", { name: "Dictation settings" });
      await sub.getByRole("button", { name: /words/i }).first().click();
      const seg = page.locator(".w-segmented").first();
      await expect(seg).toBeVisible();
      await shot(seg, page, "segmented", scheme);
      await shot(seg.locator("xpath=ancestor::section[1]"), page, "segmented-card", scheme);
    });

    test("first-run step rail", async ({ page }) => {
      await page.emulateMedia({ colorScheme: scheme });
      await page.addInitScript(() =>
        localStorage.setItem("whisper.firstrun", JSON.stringify({ step: "microphone", reached: "microphone" })),
      );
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
      await page.goto("/");
      const rail = page.locator(".fr-path");
      await expect(rail).toBeVisible();
      await shot(rail, page, "rail", scheme);
    });

    test("scrollbar: a long settings page", async ({ page }) => {
      await page.emulateMedia({ colorScheme: scheme });
      await page.setViewportSize({ width: 720, height: 420 });
      await openApp(page, DICTATION);
      await goSettingsPage(page, "General");
      await page.waitForTimeout(300);
      // The right edge of the window, where the page's own scrollbar sits.
      await shot(null, page, "scrollbar-window", scheme);
    });
  });
}
