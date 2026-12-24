import { expect, test, type Page } from "@playwright/test";
import { mockTauri, type Responses } from "./support/tauri";
import { AGENT, ASK, LIST, STEPS, job, step } from "./support/designFixtures";
import { menuPill, openMenu } from "./support/menu";

// The orchestrator's #12 live test, UI findings for #13 (CoS): each one as a test.

async function openApp(page: Page, responses: Responses) {
  await mockTauri(page, responses);
  await page.goto("/");
  await expect(menuPill(page)).toBeVisible();
}
const openAgent = async (page: Page) =>
  (await openMenu(page)).getByRole("button", { name: /^Agent/ }).first().click();

test.use({ viewport: { width: 1040, height: 720 } });

const REASON = "Asks because it sets up a job that runs later on its own.";

test("an ask's reason shows once, in its card, not again under its step", async ({ page }) => {
  const ask = { ...ASK, rule: "repeating_job" };
  const steps = [
    ...STEPS.filter((s) => s.kind !== "approval"),
    step(5, "approval", { title: "Set up a daily job", status: "waiting", request_id: ASK.id, decided: { auto: false, rule: "repeating_job" } }),
  ];
  await openApp(page, { ...AGENT, agent_requests_list: [ask], agent_job_steps: steps });
  await openAgent(page);
  await page.getByTestId("job-row-J1").click();
  const detail = page.getByTestId("job-detail");
  const card = page.getByTestId(`request-${ASK.id}`);
  await expect(card.getByText(REASON, { exact: true })).toBeVisible();
  await expect(detail.getByText(REASON, { exact: true })).toHaveCount(1);
});

test("an answered ask's step still says why it asked (no card there to say it)", async ({ page }) => {
  const steps = [
    ...STEPS.filter((s) => s.kind !== "approval"),
    step(5, "approval", { title: "Set up a daily job", status: "approved", request_id: ASK.id, decided: { auto: false, rule: "repeating_job" } }),
  ];
  await openApp(page, { ...AGENT, agent_requests_list: [], agent_job_steps: steps });
  await openAgent(page);
  await page.getByTestId("job-row-J1").click();
  await expect(page.getByTestId("job-detail").getByText(REASON, { exact: true })).toHaveCount(1);
});

test("F1: a declined job with an answer reads Declined, with the answer under it, never as a success", async ({ page }) => {
  const answer = "I didn't send it. The **timetable** is ready if you want to send it yourself.";
  const declined = job("J7", { text: "Email the timetable to Sam", status: "declined", headline: answer, created_at: "2026-12-01T09:00:00Z" });
  const done = job("J8", { text: "Find the bus times", status: "done", headline: "8:12 and 8:42", created_at: "2026-12-01T08:00:00Z" });
  await openApp(page, { ...AGENT, agent_jobs_list: { ...LIST, jobs: [declined, done] }, agent_requests_list: [], agent_job_steps: [] });
  await openAgent(page);
  const row = page.getByTestId("job-row-J7");
  await expect(row.locator(".aj-status")).toHaveText("Declined");
  await expect(row).not.toContainText("Done");
  await expect(row.locator("strong")).toHaveText("timetable");
  const look = (sel: string) =>
    page.locator(sel).evaluate((e) => {
      const s = getComputedStyle(e);
      return `${s.color}|${s.backgroundColor}|${s.borderTopColor}`;
    });
  await page.getByTestId("job-row-J8").click();
  const doneBox = await look('[data-testid="job-result"]');
  const doneLabel = await look('[data-testid="job-result"] .aj-result__label');
  await page.getByRole("button", { name: "Jobs", exact: true }).click();
  await page.getByTestId("job-row-J7").click();
  const result = page.getByTestId("job-result");
  // The box's own label is Declined, then why, then the answer: not "Result", not the done box's green.
  await expect(result.locator(".aj-result__label")).toHaveText("Declined");
  await expect(result).not.toContainText("Result");
  await expect(result.getByText("You said no, so the job stopped.")).toBeVisible();
  await expect(result.locator(".aj-md strong")).toHaveText("timetable");
  await expect(result).not.toContainText("**");
  expect(await look('[data-testid="job-result"]')).not.toBe(doneBox);
  expect(await look('[data-testid="job-result"] .aj-result__label')).not.toBe(doneLabel);
  await expect(page.getByTestId("job-detail").locator(".aj-detail__head .aj-status")).toHaveText("Declined");
});
