import { expect, test, type Page } from "@playwright/test";
import { goSettingsPage } from "./support/menu";
import { calls, mockTauri } from "./support/tauri";

// t6-23: picking any microphone but Default broke dictation, because the UI saved the device's name and
// dictation opens a device by its id. Both pickers now save the id and still show names; a name saved
// before t6-23 shows as picked until the core migrates it.

const desk = { index: "{0.0.1.00000000}.{aaaa-desk}", name: "Desk microphone", is_default: true };
const usb = { index: "{0.0.1.00000000}.{bbbb-usb}", name: "USB headset", is_default: false };
const ALLOWED = {
  supported: true,
  overall_access: "allowed",
  device_access: "allowed",
  app_access: "allowed",
  desktop_app_access: "allowed",
};

const saved = async (page: Page) => (await calls(page, "set_selected_microphone")).map((c) => c.args.deviceName);

test.describe("t6-23: first run saves the microphone by id", () => {
  const start = async (page: Page, stored: string) => {
    await mockTauri(page, {
      get_app_settings: { onboarding_completed: false, selected_model: "", bindings: {}, debug_mode: false },
      get_windows_microphone_permission_status: ALLOWED,
      get_available_microphones: [desk, usb],
      get_selected_microphone: stored,
    });
    await page.addInitScript(() =>
      localStorage.setItem("whisper.firstrun", JSON.stringify({ step: "microphone", reached: "microphone" })),
    );
    await page.goto("/");
    return page.getByRole("combobox", { name: "Microphone", exact: true });
  };

  test("picking a microphone saves its id", async ({ page }) => {
    const select = await start(page, "default");
    await select.selectOption({ label: "USB headset" });
    await expect.poll(() => saved(page)).toEqual([usb.index]);
    await expect(select.locator("option:checked")).toHaveText("USB headset");
  });

  test("a name saved before t6-23 shows its microphone as picked", async ({ page }) => {
    const select = await start(page, "USB headset");
    await expect(select.locator("option:checked")).toHaveText("USB headset");
  });
});

test.describe("t6-23: Settings › General saves the microphone by id", () => {
  const open = async (page: Page, stored: string) => {
    await mockTauri(page, {
      get_app_settings: {
        onboarding_completed: true,
        selected_model: "",
        bindings: {},
        debug_mode: false,
        post_process_enabled: false,
        selected_microphone: stored,
      },
      get_available_microphones: [desk, usb],
    });
    await page.goto("/");
    await goSettingsPage(page, "General");
    // The Microphone row's dropdown (the page also has the output device's); its button names the pick.
    return page
      .getByRole("heading", { name: "Microphone", exact: true })
      .locator("xpath=ancestor::div[.//button[@aria-expanded]][1]")
      .locator("button[aria-expanded]");
  };

  test("picking a microphone saves its id; the button names it", async ({ page }) => {
    const picker = await open(page, "default");
    await expect(picker).toHaveText("Default");
    await picker.click();
    await page.getByRole("option", { name: "USB headset" }).click();
    await expect.poll(() => saved(page)).toEqual([usb.index]);
    await expect(picker).toHaveText("USB headset");
  });

  test("a stored id shows its microphone's name", async ({ page }) => {
    await expect(await open(page, usb.index)).toHaveText("USB headset");
  });

  test("a name saved before t6-23 shows as picked", async ({ page }) => {
    await expect(await open(page, "Desk microphone")).toHaveText("Desk microphone");
  });
});
