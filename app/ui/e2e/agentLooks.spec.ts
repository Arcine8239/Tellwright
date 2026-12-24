import { expect, test, type Page } from "@playwright/test";
import { mockTauri, type Responses } from "./support/tauri";
import { AGENT, LIST } from "./support/designFixtures";
import { goSection, menuPill } from "./support/menu";

// Two looks faults on the Agent page: the $2 pause's buttons sat
// tight under the words and were not level, and an agent that can't be reached told the user to turn on
// work mode.

async function openAgent(page: Page, responses: Responses) {
  await mockTauri(page, responses);
  await page.goto("/");
  await expect(menuPill(page)).toBeVisible();
  await goSection(page, "Agent");
}

test.use({ viewport: { width: 1040, height: 720 } });

test("the $2 pause's Stop and Continue are level, the same height, and clear of the words", async ({ page }) => {
  await openAgent(page, { ...AGENT, agent_jobs_list: LIST, agent_requests_list: [] });
  await page.getByTestId("job-row-J2").click();
  const pause = page.getByTestId("job-detail").locator(".aj-ceiling");
  const stop = (await pause.getByRole("button", { name: "Stop", exact: true }).boundingBox())!;
  const go = (await pause.getByRole("button", { name: "Continue" }).boundingBox())!;
  const note = (await pause.locator(".aj-result__note").first().boundingBox())!;
  expect(Math.abs(stop.height - go.height)).toBeLessThanOrEqual(0.5);
  expect(Math.abs(stop.y - go.y)).toBeLessThanOrEqual(0.5);
  expect(stop.y - (note.y + note.height)).toBeGreaterThanOrEqual(10);
});

const ASK_BOX: [string, unknown, string][] = [
  ["can't be reached", { __error: "sidecar not running" }, "Can't reach the agent"],
  ["is off", { state: "off", badge: 0, detail: null }, "Turn on work mode to ask the agent"],
  ["is ready", { state: "idle", badge: 0, detail: null }, "Ask the agent to do something"],
];

for (const [when, state, words] of ASK_BOX) {
  test(`the ask box, when the agent ${when}, says so`, async ({ page }) => {
    await openAgent(page, { ...AGENT, agent_state: state });
    await expect(page.getByRole("textbox", { name: "Ask the agent" })).toHaveAttribute("placeholder", words);
  });
}
