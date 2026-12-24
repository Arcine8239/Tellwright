import { expect, test, type Page } from "@playwright/test";
import { calls, emit, mockTauri, respond, type Responses } from "./support/tauri";
import { goSettingsPage } from "./support/menu";

// The user's own switch for decision 67's capture (CoS ruling on VB LM-M2; Dict Backend):
// "Keep my last dictations for 7 days to help fix mistakes". Off by default,
// on only by the user's click; turning it off deletes every kept dictation. While it's on, a small
// indicator says so and can turn it off.

const SWITCH = "Keep my last dictations for 7 days to help fix mistakes";

async function openGeneral(page: Page, responses: Responses) {
  await mockTauri(page, responses);
  await page.goto("/");
  await goSettingsPage(page, "General");
  await expect(page.getByRole("heading", { level: 1, name: "General" })).toBeVisible();
}
const keepSwitch = (page: Page) => page.getByRole("switch", { name: SWITCH });
const indicator = (page: Page) => page.getByTestId("keep-dictations-indicator");
// The input is visually hidden; a person clicks the track, its label (as settings.spec does).
const toggle = (page: Page) => keepSwitch(page).locator("xpath=..").click();

test("the switch is off by default, says what it keeps and for how long, and no indicator shows", async ({ page }) => {
  await openGeneral(page, { keep_dictations_get: false, keep_dictations_set: true });
  await expect(keepSwitch(page)).not.toBeChecked();
  await expect(page.getByText("Stays on this PC. Deleted after 7 days, or as soon as you turn this off.")).toBeVisible();
  await expect(indicator(page)).toHaveCount(0);
  expect(await calls(page, "keep_dictations_set")).toEqual([]);
});

test("the user's click turns it on, and the indicator shows while it's on", async ({ page }) => {
  await openGeneral(page, { keep_dictations_get: false, keep_dictations_set: true });
  await toggle(page);
  expect((await calls(page, "keep_dictations_set")).map((c) => c.args)).toEqual([{ on: true }]);
  await expect(keepSwitch(page)).toBeChecked();
  await expect(indicator(page)).toContainText("Keeping your dictations for 7 days");
});

test("the indicator turns it off, which deletes what was kept, and the switch follows the event", async ({ page }) => {
  await openGeneral(page, { keep_dictations_get: true, keep_dictations_set: false });
  await expect(keepSwitch(page)).toBeChecked();
  await indicator(page).getByRole("button", { name: "Turn off and delete" }).click();
  expect((await calls(page, "keep_dictations_set")).map((c) => c.args)).toEqual([{ on: false }]);
  await expect(indicator(page)).toHaveCount(0);
  await expect(keepSwitch(page)).not.toBeChecked();
  // The core's event (another window, or the tray) moves both.
  await emit(page, "keep-dictations", true);
  await expect(indicator(page)).toBeVisible();
  await expect(keepSwitch(page)).toBeChecked();
});

test("a failed change says so and leaves the switch as it was", async ({ page }) => {
  await openGeneral(page, { keep_dictations_get: false, keep_dictations_set: { __error: "settings: database is locked" } });
  await toggle(page);
  await expect(page.getByRole("alert")).toContainText("Couldn’t change this: settings: database is locked");
  await expect(keepSwitch(page)).not.toBeChecked();
  await expect(indicator(page)).toHaveCount(0);
});

// CoS: a screen reader on a Settings switch hears its explanation too, not only its name. Every row
// shows its help under the label (5-DAYLIGHT: no info icon).
test("the switch is described by its explanation: the privacy switch and Start hidden alike", async ({ page }) => {
  await openGeneral(page, { keep_dictations_get: false, keep_dictations_set: true });
  await expect(keepSwitch(page)).toHaveAccessibleDescription("Stays on this PC. Deleted after 7 days, or as soon as you turn this off.");
  await expect(page.getByRole("switch", { name: "Start hidden" })).toHaveAccessibleDescription("Launch to system tray without opening the window.");
  // One copy, on screen: the switch's description is the line under its label.
  await expect(page.getByText("Launch to system tray without opening the window.")).toHaveCount(1);
  await expect(page.getByText("Launch to system tray without opening the window.")).toBeVisible();
});

// VC (CoS accepted): the footer's button deletes what was kept, so it says so.
test("the footer's button says it deletes: Turn off and delete", async ({ page }) => {
  await openGeneral(page, { keep_dictations_get: true, keep_dictations_set: false });
  await expect(indicator(page).getByRole("button", { name: "Turn off and delete" })).toBeVisible();
});

// vc-kd-L1: a read that fails never shows a false "off". It retries once by itself; then the switch
// and the footer say the setting couldn't be checked, with Retry, until a read or the core's event says.
test("a failed read never shows off: it retries once, then says it couldn't check, with Retry", async ({ page }) => {
  await openGeneral(page, { keep_dictations_get: { __error: "settings: database is locked" }, keep_dictations_set: true });
  await expect.poll(async () => (await calls(page, "keep_dictations_get")).length).toBeGreaterThanOrEqual(2);
  await expect(page.getByText("Couldn’t check this setting.", { exact: false }).first()).toBeVisible();
  await expect(keepSwitch(page)).toHaveCount(0);
  await expect(page.getByTestId("keep-dictations-unknown")).toBeVisible();
  // The setting is in fact on: Retry reads it, and both places show it.
  await respond(page, "keep_dictations_get", true);
  await page.getByRole("button", { name: "Retry" }).first().click();
  await expect(keepSwitch(page)).toBeChecked();
  await expect(indicator(page)).toBeVisible();
  await expect(page.getByTestId("keep-dictations-unknown")).toHaveCount(0);
});

test("after a failed read, the core's event settles it", async ({ page }) => {
  await openGeneral(page, { keep_dictations_get: { __error: "settings: database is locked" }, keep_dictations_set: true });
  await expect(page.getByTestId("keep-dictations-unknown")).toBeVisible();
  await emit(page, "keep-dictations", false);
  await expect(keepSwitch(page)).not.toBeChecked();
  await expect(page.getByTestId("keep-dictations-unknown")).toHaveCount(0);
});
