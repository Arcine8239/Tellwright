import { expect, test, type Page } from "@playwright/test";
import { baseState, mockIpc, openMeeting } from "./support/meetingsMock";
import { mockTauri } from "./support/tauri";
import { openMenu } from "./support/menu";

// Design pass (CoS, after Dict FE's tab row hid two tabs at 720): every tab row Meetings FE owns
// (the meeting's tabs, Words' views, the Dashboard's tabs) lies fully inside its container and the
// window at 720 and 1040: nothing clipped, nothing scrolled out of sight.

/** Each tab in `selector`'s row that sticks out of the row, the window, or any ancestor that clips. */
async function clipped(page: Page, selector: string) {
  return page.evaluate((sel) => {
    const row = document.querySelector(sel) as HTMLElement | null;
    if (!row) return ["(no tab row)"];
    const tabs = Array.from(row.querySelectorAll<HTMLElement>('[role="tab"], [role="radio"], button')).filter(
      (t) => t.getBoundingClientRect().width > 0,
    );
    const clips: DOMRect[] = [row.getBoundingClientRect(), new DOMRect(0, 0, document.documentElement.clientWidth, 1e6)];
    for (let el = row.parentElement; el; el = el.parentElement) {
      const s = getComputedStyle(el);
      if (s.overflowX !== "visible" || s.overflowY !== "visible") clips.push(el.getBoundingClientRect());
    }
    const out = tabs
      .filter((t) => {
        const r = t.getBoundingClientRect();
        return clips.some((c) => r.left < c.left - 0.5 || r.right > c.right + 0.5);
      })
      .map((t) => t.textContent?.trim() ?? "?");
    if (row.scrollWidth > row.clientWidth + 1) out.push(`(the row scrolls: ${row.scrollWidth} > ${row.clientWidth})`);
    return out;
  }, selector);
}

for (const width of [720, 1040]) {
  test(`the meeting's tabs fit at ${width} px`, async ({ page }) => {
    await page.setViewportSize({ width, height: 760 });
    await mockIpc(page, baseState());
    await openMeeting(page);
    await expect(page.getByRole("tab", { name: "Your notes" })).toBeVisible();
    expect(await clipped(page, '[data-testid="route-meetings"] [role="tablist"]')).toEqual([]);
  });

  test(`Words' views fit at ${width} px`, async ({ page }) => {
    await page.setViewportSize({ width, height: 760 });
    await mockTauri(page, {
      words_list: [
        { id: 1, text: "Wispr", heard: ["whisper"], pending: ["whisper"], off: [], kind: "replacement", source: "draft", state: "suggested", pinned: false, hits: 0, created: "2026-11-28T10:00:00Z", last_used: null },
      ],
      words_learning_get: { from_drafts: true, after_paste: null },
    });
    await page.goto("/");
    await (await openMenu(page)).getByRole("button", { name: /^Dictation/ }).first().click();
    await page.getByRole("button", { name: "Your words" }).click();
    await expect(page.getByRole("radio", { name: /^To review/ })).toBeVisible();
    expect(await clipped(page, '.ds-words-tools [role="radiogroup"]')).toEqual([]);
  });

}

// 520 and 360 px are what 1040 and 720 become at 200% zoom.
for (const width of [1040, 720, 520, 360]) {
  test(`the Dashboard's tabs wrap inside their row at ${width} px, however many and however long`, async ({ page }) => {
    await page.setViewportSize({ width, height: 760 });
    const names = ["Notes", "Everything", "Weekly planning", "Inbox triage", "Release checklist", "Reading list", "Travel", "Groceries", "Averyveryveryveryveryveryveryveryveryveryveryveryveryverylongunbrokenname"];
    const tabs = names.map((name, i) => ({ id: i + 1, name, position: i }));
    await mockTauri(page, { agent_state: { state: "idle", badge: 0 }, agent_dashboard_get: { tabs, blocks: [] }, agent_dashboard_apply: null });
    await page.goto("/");
    await (await openMenu(page)).getByRole("button", { name: "Dashboard", exact: true }).first().click();
    await expect(page.getByRole("tab", { name: "Groceries" })).toBeAttached();
    expect(await clipped(page, '[data-testid="route-dashboard"] [role="tablist"]')).toEqual([]);
  });
}
