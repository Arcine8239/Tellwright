import { expect, type Page } from "@playwright/test";
import { HOME_BLOCKS, richSamples, stressSamples, type Sample } from "../../src/blocks/gallery/samples";
import { goSection } from "./menu";
import { mockTauri } from "./tauri";

// The app's own Dashboard page, filled with the gallery's invented blocks, and the two measures of a real layout.

const TABS = [
  { id: 1, name: "Home", position: 0 },
  { id: 2, name: "Hard cases", position: 1 },
];

/** The real app on mocked IPC, on its Dashboard page, with a believable tab and one of hard cases. */
export async function openFilledDashboard(page: Page, tab: "Home" | "Hard cases" = "Home") {
  const now = Date.now();
  const rich = richSamples(now);
  const rows = (id: number, list: Sample[]) =>
    list.map((s, i) => ({ id: id * 1000 + i, tab: id, block_type: s.type, fields: s.fields, pinned: false, origin: "agent", user_edited: false }));
  const blocks = [...rows(1, HOME_BLOCKS.map((type) => ({ type, fields: rich[type]! }))), ...rows(2, stressSamples(now))];
  await mockTauri(page, { agent_state: { state: "idle", badge: 0 }, agent_dashboard_apply: null });
  await page.addInitScript(
    ({ tabs, blocks }) => {
      const w = window as any;
      const invoke = w.__TAURI_INTERNALS__.invoke;
      w.__TAURI_INTERNALS__.invoke = async (cmd: string, args: any = {}) =>
        cmd === "agent_dashboard_get" ? { tabs, blocks: args.tab == null ? [] : blocks.filter((b: any) => b.tab === args.tab) } : invoke(cmd, args);
    },
    { tabs: TABS, blocks },
  );
  await page.goto("/");
  await goSection(page, "Dashboard");
  await expect(page.getByTestId("route-dashboard")).toBeVisible();
  if (tab !== "Home") await page.getByRole("tab", { name: tab }).click();
  await expect(page.locator(".wb").first()).toBeVisible();
  await page.evaluate(() => document.fonts.ready);
}

/** The app scrolls inside its own element, so a full-page shot stops at the first screen: make the window as tall as
 *  what it scrolls. Says the height it ended at. */
export async function showWholePage(page: Page) {
  const { width } = page.viewportSize()!;
  const missing = () =>
    page.locator(".wb").first().evaluate((e) => {
      let p = e.parentElement;
      while (p && !(p.scrollHeight > p.clientHeight + 1 && /auto|scroll/.test(getComputedStyle(p).overflowY))) p = p.parentElement;
      return p ? p.scrollHeight - p.clientHeight : 0;
    });
  for (let i = 0; i < 5; i++) {
    const more = await missing();
    if (!more) break;
    await page.setViewportSize({ width, height: page.viewportSize()!.height + more });
    await page.waitForTimeout(300);
  }
  expect(await missing()).toBe(0);
  const last = (await page.locator(".wb").last().boundingBox())!;
  expect(last.y + last.height).toBeLessThanOrEqual(page.viewportSize()!.height);
}

/** Everything that runs past its card's sides or floor, words included, unless it scrolls or is cut inside the card
 *  on purpose. */
export const tooWide = (page: Page) =>
  page.evaluate(() =>
    [...document.querySelectorAll<HTMLElement>(".wb")].flatMap((card) => {
      const edge = card.getBoundingClientRect();
      const bad: string[] = [];
      const look = (from: Element, b: DOMRect, name: string) => {
        if (!b.width || !from.checkVisibility()) return;
        let p: Element | null = from;
        while (p && p !== card && getComputedStyle(p).overflowX === "visible") p = p.parentElement;
        if (p !== card) return;
        const side = Math.max(b.right - edge.right, edge.left - b.left);
        const floor = b.bottom - edge.bottom;
        if (side > 1) bad.push(`${card.dataset.block} ${name} +${Math.round(side)}px`);
        else if (floor > 1) bad.push(`${card.dataset.block} ${name} +${Math.round(floor)}px below`);
      };
      // The element itself must be on the screen: what a closed <details> holds is not, though its parent is.
      for (const e of card.querySelectorAll("*")) if (e.parentElement && e.checkVisibility()) look(e.parentElement, e.getBoundingClientRect(), `${e.tagName}.${e.getAttribute("class")}`);
      const walk = document.createTreeWalker(card, NodeFilter.SHOW_TEXT);
      for (let n = walk.nextNode(); n; n = walk.nextNode()) {
        if (!n.textContent?.trim()) continue;
        const range = document.createRange();
        range.selectNodeContents(n);
        look(n.parentElement!, range.getBoundingClientRect(), `"${n.textContent.slice(0, 20)}"`);
      }
      return bad.slice(0, 3);
    }),
  );

/** Opens every closed <details>, so what it holds is measured too. Says how many it opened. */
export const openAllDetails = (page: Page) =>
  page.evaluate(() => {
    const closed = document.querySelectorAll<HTMLDetailsElement>(".wb details:not([open])");
    for (const d of closed) d.open = true;
    return closed.length;
  });

/** Every word broken over two lines though its whole string would fit across the card. */
export const brokenWords = (page: Page) =>
  page.evaluate(() => {
    const pen = document.createElement("canvas").getContext("2d")!;
    return [...document.querySelectorAll<HTMLElement>(".wb")].flatMap((card) => {
      const box = getComputedStyle(card);
      const room = card.clientWidth - parseFloat(box.paddingLeft) - parseFloat(box.paddingRight);
      const bad: string[] = [];
      const walk = document.createTreeWalker(card, NodeFilter.SHOW_TEXT);
      for (let n = walk.nextNode(); n; n = walk.nextNode()) {
        const text = n.textContent ?? "";
        // Words in a closed <details> aren't on the screen, and the browser lays them out in no width at all.
        if (!n.parentElement!.checkVisibility()) continue;
        const style = getComputedStyle(n.parentElement!);
        pen.font = `${style.fontWeight} ${style.fontSize} ${style.fontFamily}`;
        for (const s of text.matchAll(/\S+/g)) {
          if (pen.measureText(s[0]).width > room * 0.97) continue;
          for (const w of s[0].matchAll(/[\p{L}\p{N}]{2,}/gu)) {
            const range = document.createRange();
            range.setStart(n, s.index + w.index);
            range.setEnd(n, s.index + w.index + w[0].length);
            const tops = [...range.getClientRects()].filter((r) => r.width > 0).map((r) => Math.round(r.top));
            if (tops.length && Math.max(...tops) - Math.min(...tops) > 6) bad.push(`${card.dataset.block}: "${w[0]}" in ${n.parentElement!.tagName}.${n.parentElement!.className}`);
          }
        }
      }
      return bad.slice(0, 3);
    });
  });
