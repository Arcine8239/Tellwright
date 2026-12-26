import { expect, test, type Page } from "@playwright/test";
import catalogue from "../src/blocks/catalogue.json" with { type: "json" };
import { goSection } from "./support/menu";
import { calls, emit, mockTauri, respond, type Responses } from "./support/tauri";

// t8 Task 4 (G3-BLOCKS): the dashboard host on mocked IPC. Blocks render through the Component
// Library's <Block/>; the user's edits, pins and removals go to the core as typed ops.

type Row = { id: number; tab: number; block_type: string; fields: unknown; pinned: boolean; origin: "agent" | "user"; user_edited: boolean };
const TABS = [
  { id: 1, name: "Notes", position: 0 },
  { id: 2, name: "Everything", position: 1 },
];
const row = (id: number, tab: number, block_type: string, fields: unknown, extra: Partial<Row> = {}): Row => ({
  id,
  tab,
  block_type,
  fields,
  pinned: false,
  origin: "agent",
  user_edited: false,
  ...extra,
});

const NOTES_TABLE = row(10, 1, "notes_table", { title: "Running notes", columns: ["Note"], rows: [["Milk"]] });
const TIMER = row(11, 1, "timer", { label: "Tea", seconds: 600, started_at: new Date(Date.now() - 5_000).toISOString() });
const EVERY = (catalogue.blocks as { type: string; example: unknown }[]).map((b, i) => row(100 + i, 2, b.type, b.example));

/** Answers agent_dashboard_get per tab, like the core. */
async function openDashboard(page: Page, blocks: Row[], extra: Responses = {}) {
  await mockTauri(page, { agent_state: { state: "idle", badge: 0 }, agent_dashboard_apply: null, ...extra });
  await page.addInitScript(
    ({ tabs, blocks }) => {
      const w = window as any;
      const invoke = w.__TAURI_INTERNALS__.invoke;
      w.__TAURI_INTERNALS__.invoke = async (cmd: string, args: any = {}) => {
        if (cmd === "agent_dashboard_get" && !("agent_dashboard_get" in w.__mock.responses)) {
          w.__mock.calls.push({ cmd, args });
          return { tabs, blocks: args.tab == null ? [] : blocks.filter((b: any) => b.tab === args.tab) };
        }
        return invoke(cmd, args);
      };
    },
    { tabs: TABS, blocks },
  );
  await page.goto("/");
  await goSection(page, "Dashboard");
  await expect(page.getByTestId("route-dashboard")).toBeVisible();
}

const applied = async (page: Page) => (await calls(page, "agent_dashboard_apply")).map((c) => c.args.op);

test.describe("dashboard", () => {
  test("every catalogue block type renders from its example", async ({ page }) => {
    await openDashboard(page, [NOTES_TABLE, ...EVERY]);
    await page.getByRole("tab", { name: "Everything" }).click();
    for (const b of EVERY) {
      const el = page.locator(`[data-block-id="${b.id}"] [data-block="${b.block_type}"]`);
      await expect(el, b.block_type).toBeAttached();
      await expect(el, b.block_type).not.toHaveAttribute("data-state", /invalid|unsupported/);
    }
  });

  test("tabs switch with the mouse and the arrow keys", async ({ page }) => {
    await openDashboard(page, [NOTES_TABLE, ...EVERY]);
    const notes = page.getByRole("tab", { name: "Notes" });
    await expect(notes).toHaveAttribute("aria-selected", "true");
    await notes.focus();
    await page.keyboard.press("ArrowRight");
    await expect(page.getByRole("tab", { name: "Everything" })).toHaveAttribute("aria-selected", "true");
    await expect(page.getByRole("tab", { name: "Everything" })).toBeFocused();
  });

  test("editing a notes_table cell sends update_block with the whole fields", async ({ page }) => {
    await openDashboard(page, [NOTES_TABLE]);
    const cell = page.getByRole("textbox", { name: "Note 1" });
    await cell.fill("Oat milk");
    await cell.press("Enter");
    await expect.poll(() => applied(page)).toContainEqual({
      op: "update_block",
      block_id: 10,
      fields: { title: "Running notes", columns: ["Note"], rows: [["Oat milk"]] },
    });
  });

  test("a refused edit is undone and says why", async ({ page }) => {
    await openDashboard(page, [NOTES_TABLE], { agent_dashboard_apply: { __error: "storage: database is locked" } });
    const cell = page.getByRole("textbox", { name: "Note 1" });
    await cell.fill("Oat milk");
    await cell.press("Enter");
    await expect(page.getByRole("alert")).toContainText("Couldn't save that change");
    await expect(cell).toHaveValue("Milk");
  });

  test("Retry on a failed block re-runs its job by id, never with the block's text", async ({ page }) => {
    const failed = row(15, 1, "text", { body: "x", status: { state: "error", message: "The page didn't load", job_id: "j17" } });
    await openDashboard(page, [failed]);
    await page.getByRole("button", { name: "Ask Tellwright to retry" }).click();
    await expect.poll(async () => (await calls(page, "agent_job_retry")).map((c) => c.args)).toEqual([{ blockId: 15, jobId: "j17" }]);
    expect(await calls(page, "agent_block_job_send")).toEqual([]);
    expect(await calls(page, "agent_job_send")).toEqual([]);
  });

  test("Retry on a failed block with no job asks the agent to refresh that block", async ({ page }) => {
    await openDashboard(page, [row(16, 1, "text", { body: "x", status: { state: "error", message: "Couldn't fetch" } })]);
    await page.getByRole("button", { name: "Ask Tellwright to retry" }).click();
    await expect.poll(async () => (await calls(page, "agent_block_job_send")).map((c) => String(c.args.text))).toEqual([expect.stringContaining("16")]);
    // A block's job is never sent as words the user typed.
    expect(await calls(page, "agent_job_send")).toEqual([]);
  });

  test("a running timer counts down", async ({ page }) => {
    await openDashboard(page, [TIMER]);
    const timer = page.locator('[data-block="timer"]');
    const first = await timer.innerText();
    await expect.poll(() => timer.innerText(), { timeout: 4_000 }).not.toBe(first);
  });

  test("pin and unpin send pin_block and show the HUD", async ({ page }) => {
    // The app has a "hud" window (tauri.conf.json); the mock lists it so WebviewWindow.getByLabel finds it.
    await openDashboard(page, [TIMER], { "plugin:window|get_all_windows": ["main", "hud"] });
    await page.locator('[data-block-id="11"]').hover();
    await page.getByRole("button", { name: "Pin Tea" }).click();
    await expect(page.getByRole("button", { name: "Unpin Tea" })).toHaveAttribute("aria-pressed", "true");
    await page.getByRole("button", { name: "Unpin Tea" }).click();
    await expect.poll(() => applied(page)).toEqual([
      { op: "pin_block", block_id: 11, pinned: true },
      { op: "pin_block", block_id: 11, pinned: false },
    ]);
    const shows = (await calls(page)).filter((c) => c.cmd.includes("show"));
    expect(shows.length).toBeGreaterThan(0);
  });

  test("remove asks inline, then sends remove_block", async ({ page }) => {
    await openDashboard(page, [NOTES_TABLE]);
    await page.locator('[data-block-id="10"]').hover();
    await page.getByRole("button", { name: "Remove Running notes" }).click();
    await page.getByRole("button", { name: "Keep" }).click();
    expect(await applied(page)).toEqual([]);
    await page.locator('[data-block-id="10"]').hover();
    await page.getByRole("button", { name: "Remove Running notes" }).click();
    await page.getByRole("button", { name: "Remove", exact: true }).click();
    await expect(page.locator('[data-block-id="10"]')).toHaveCount(0);
    expect(await applied(page)).toEqual([{ op: "remove_block", block_id: 10 }]);
  });

  test("an unknown block type shows the unsupported note", async ({ page }) => {
    await openDashboard(page, [row(12, 1, "iframe", { src: "https://x.example" })]);
    await expect(page.locator('[data-block="iframe"]')).toHaveAttribute("data-state", "unsupported");
  });

  test("the agent's TabChanged refreshes the open tab", async ({ page }) => {
    const blocks = [NOTES_TABLE];
    await openDashboard(page, blocks);
    await respond(page, "agent_dashboard_get", { tabs: TABS, blocks: [NOTES_TABLE, row(13, 1, "list", { title: "Shopping", items: ["eggs"] })] });
    await emit(page, "agent", { type: "TabChanged", id: 1 });
    await expect(page.locator('[data-block-id="13"]')).toBeVisible();
  });

  test("first run: no tabs explains the dashboard and offers the agent", async ({ page }) => {
    await mockTauri(page, { agent_state: { state: "idle", badge: 0 }, agent_dashboard_get: { tabs: [], blocks: [] } });
    await page.goto("/");
    await goSection(page, "Dashboard");
    await expect(page.getByText("Your dashboard is empty")).toBeVisible();
    await expect(page.getByRole("button", { name: "Ask the agent" })).toBeVisible();
  });

  test("a failed read offers a retry", async ({ page }) => {
    await mockTauri(page, { agent_state: { state: "idle", badge: 0 }, agent_dashboard_get: { __error: "storage: database is locked" } });
    await page.goto("/");
    await goSection(page, "Dashboard");
    await expect(page.getByRole("alert")).toContainText("Couldn't load the dashboard");
    await respond(page, "agent_dashboard_get", { tabs: TABS, blocks: [] });
    await page.getByRole("button", { name: "Try again" }).click();
    await expect(page.getByRole("tab", { name: "Notes" })).toBeVisible();
  });
});

test.describe("pinned HUD window", () => {
  test("shows only the pinned blocks, compact, and unpins", async ({ page }) => {
    await mockTauri(page, { agent_state: { state: "idle", badge: 0 }, agent_dashboard_apply: null }, "hud");
    await page.addInitScript(
      ({ tabs, blocks }) => {
        const w = window as any;
        const invoke = w.__TAURI_INTERNALS__.invoke;
        w.__TAURI_INTERNALS__.invoke = async (cmd: string, args: any = {}) =>
          cmd === "agent_dashboard_get"
            ? { tabs, blocks: args.tab == null ? [] : blocks.filter((b: any) => b.tab === args.tab) }
            : invoke(cmd, args);
      },
      { tabs: TABS, blocks: [{ ...TIMER, pinned: true }, NOTES_TABLE] },
    );
    await page.goto("/");
    await expect(page.getByTestId("hud")).toBeVisible();
    await expect(page.locator(".wb--hud")).toHaveCount(1);
    await expect(page.locator('[data-block="timer"]')).toBeVisible();
    await page.getByRole("button", { name: "Unpin Tea" }).click();
    await expect.poll(() => applied(page)).toContainEqual({ op: "pin_block", block_id: 11, pinned: false });
  });
});
