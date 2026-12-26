import { expect, test, type Page } from "@playwright/test";
import { goSection, goSettingsPage } from "./support/menu";
import { mockTauri } from "./support/tauri";
import { answerChats, RICH, RICH_BOARD } from "./support/richSample";

// The shell is the window's height and the page scrolls inside it: the document itself never does,
// and an open chat's reply box is in view however long the answer is (captures of 26a1d157).

const SIZES = [
  { width: 1040, height: 720 },
  { width: 720, height: 600 },
] as const;
const SCHEMES = ["light", "dark"] as const;

/** What reaches below the window and is not held by the shell's scroller, for the failure message. */
const escaped = (page: Page) =>
  page.evaluate(() =>
    Array.from(document.querySelectorAll<HTMLElement>("body *"))
      .filter((e) => getComputedStyle(e).position === "absolute" && !e.offsetParent?.closest(".shell-panel"))
      .filter((e) => e.getBoundingClientRect().bottom > window.innerHeight + 0.5)
      .map((e) => `${e.tagName.toLowerCase()}.${e.getAttribute("class")} at ${Math.round(e.getBoundingClientRect().bottom)}px`),
  );

/** The document is no taller and no wider than the window, so nothing can scroll the shell away. */
async function fits(page: Page, where: string) {
  const size = await page.evaluate(() => ({
    over: document.documentElement.scrollHeight - window.innerHeight,
    wide: document.documentElement.scrollWidth - window.innerWidth,
  }));
  expect.soft(size, `${where}: ${(await escaped(page)).join(", ")}`).toEqual({ over: 0, wide: 0 });
}

const tableOf = (rows: number) =>
  `Every delivery this year:\n\n| Delivery | Day | Cost |\n|---|---|---|\n${Array.from({ length: rows }, (_, i) => `| Order ${i + 1} | ${(i % 28) + 1} May | $${i + 10} |`).join("\n")}\n\nThat is all of them.`;

/** The newest chat, answered with a table of 40 rows. */
async function longChat(page: Page) {
  await mockTauri(page, RICH);
  await answerChats(page);
  await page.addInitScript((answer) => {
    const w = window as unknown as Record<string, any>;
    const invoke = w.__TAURI_INTERNALS__.invoke;
    w.__TAURI_INTERNALS__.invoke = async (cmd: string, args: any = {}) => {
      const got = await invoke(cmd, args);
      if (cmd !== "agent_job_steps" || args.job !== "c1") return got;
      return got.map((s: any) => (s.kind === "answer" ? { ...s, result_full: answer } : s));
    };
  }, tableOf(40));
  await page.goto("/");
  await goSection(page, "Agent");
  await page.getByRole("tab", { name: "Chat" }).click();
  await expect(page.getByRole("cell", { name: "Order 1", exact: true })).toBeVisible();
  await replyMeasured(page);
}

/** The scroller learns the reply box's height in the next frame drawn (a ResizeObserver): on a busy
 * machine keys and scripts get in before that frame, so wait for it before measuring. */
const replyMeasured = (page: Page) =>
  expect
    .poll(
      () =>
        page.locator(".shell-scroll").evaluate((s) => {
          const tall = document.querySelector<HTMLElement>(".cc")!.offsetHeight;
          const style = getComputedStyle(s);
          return parseFloat(style.scrollPaddingBottom) >= tall && parseFloat(style.getPropertyValue("--chat-reply-h")) === tall;
        }),
      { message: "the scroller has the reply box's height" },
    )
    .toBe(true);

const reply = (page: Page) => page.getByRole("textbox", { name: "Message the agent" });

/** Whole inside the window, and the topmost thing at its own middle. */
async function replyInView(page: Page, where: string) {
  await expect
    .poll(
      () =>
        reply(page).evaluate((box) => {
          const r = box.getBoundingClientRect();
          const at = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
          return { whole: r.top >= 0 && r.bottom <= window.innerHeight, onTop: at === box };
        }),
      { message: `${where}: the reply box`, timeout: 2000 },
    )
    .toEqual({ whole: true, onTop: true });
}

for (const size of SIZES) {
  for (const scheme of SCHEMES) {
    test(`no page's document is taller than its window, ${size.width}×${size.height} ${scheme}`, async ({ page }) => {
      test.setTimeout(90_000);
      await page.setViewportSize(size);
      await page.emulateMedia({ colorScheme: scheme });
      await mockTauri(page, { ...RICH, agent_dashboard_get: RICH_BOARD });
      await answerChats(page);
      await page.goto("/");
      for (const name of ["Dashboard", "Meetings", "Dictation", "Agent", "Settings"]) {
        await goSection(page, name);
        await fits(page, name);
      }
      for (const name of ["General", "AI models", "About"]) {
        await goSettingsPage(page, name);
        await fits(page, name);
      }
      await goSection(page, "Agent");
      await page.getByRole("tab", { name: "Chat" }).click();
      await expect(reply(page)).toBeAttached();
      await fits(page, "the open chat");
    });

    test(`the reply box stays in view under a 40-row table, ${size.width}×${size.height} ${scheme}`, async ({ page }) => {
      await page.setViewportSize(size);
      await page.emulateMedia({ colorScheme: scheme });
      await longChat(page);
      await replyInView(page, "as the chat opens");
      await fits(page, "the long chat");
      // Scrolled to the end, and part way: it is still there, and hides none of the answer's end.
      const scroller = page.locator(".shell-scroll");
      for (const part of [0.5, 1, 0]) {
        await scroller.evaluate((s, p) => s.scrollTo({ top: (s.scrollHeight - s.clientHeight) * p, behavior: "instant" }), part);
        await replyInView(page, `scrolled ${part}`);
      }
      await scroller.evaluate((s) => s.scrollTo({ top: s.scrollHeight, behavior: "instant" }));
      const end = await page.getByText("That is all of them.").boundingBox();
      const top = await page.locator(".cc").boundingBox();
      expect(end!.y + end!.height).toBeLessThanOrEqual(top!.y);
    });

    test(`a focused control is not left under the reply box, ${size.width}×${size.height} ${scheme}`, async ({ page }) => {
      await page.setViewportSize(size);
      await page.emulateMedia({ colorScheme: scheme });
      await longChat(page);
      // Tab through the chat: every control that takes focus above the reply box is in the clear.
      await page.getByRole("heading", { level: 1, name: "Monitor prices" }).focus();
      const covered: string[] = [];
      for (let i = 0; i < 14; i++) {
        await page.keyboard.press("Tab");
        const under = await page.evaluate(() => {
          const el = document.activeElement as HTMLElement;
          const composer = document.querySelector(".cc")!;
          if (composer.contains(el)) return null;
          const r = el.getBoundingClientRect();
          return r.bottom > composer.getBoundingClientRect().top + 0.5 && r.height < 200
            ? `${el.tagName.toLowerCase()} "${(el.textContent ?? "").slice(0, 30)}"`
            : "";
        });
        if (under === null) break;
        if (under) covered.push(under);
      }
      expect(covered).toEqual([]);
    });
  }
}

// VC's Low on 23061630: a long draft makes the reply box taller than any fixed allowance.
for (const size of SIZES) {
  test(`a tall draft's reply box hides no control scrolled into view, ${size.width}×${size.height}`, async ({ page }) => {
    await page.setViewportSize(size);
    await longChat(page);
    await reply(page).fill(Array.from({ length: 20 }, (_, i) => `Line ${i + 1} of a long message`).join("\n"));
    await replyInView(page, "with a long draft");
    await replyMeasured(page);
    // Every control of the chat, the ones under the long table too: brought up from below, as focus does.
    const buttons = page.locator(".th button");
    expect(await buttons.count()).toBeGreaterThan(5);
    for (const button of await buttons.all()) {
      await page.locator(".shell-scroll").evaluate((s) => s.scrollTo({ top: 0, behavior: "instant" }));
      const clear = await button.evaluate((el) => {
        el.scrollIntoView({ block: "nearest", behavior: "instant" });
        return el.getBoundingClientRect().bottom <= document.querySelector(".cc")!.getBoundingClientRect().top + 0.5;
      });
      expect(clear, (await button.textContent()) ?? "").toBe(true);
    }
  });
}

// A card's Deny and Allow stay in view while any of it is (G8): above the reply box, not under it.
for (const size of SIZES) {
  test(`the asking card's buttons stick above the reply box, ${size.width}×${size.height}`, async ({ page }) => {
    await page.setViewportSize(size);
    await longChat(page);
    const card = page.locator(".agent-request");
    // The card's foot, where its buttons belong, 40px under the reply box's top edge.
    const under = await card.evaluate((el) => {
      const scroller = el.closest(".shell-scroll")!;
      const top = () => document.querySelector(".cc")!.getBoundingClientRect().top;
      scroller.scrollTo({ top: scroller.scrollTop + el.getBoundingClientRect().bottom - (top() + 40), behavior: "instant" });
      return Math.round(el.getBoundingClientRect().bottom - top());
    });
    expect(under).toBe(40);
    const buttons = card.locator(".agent-request__actions button");
    expect(await buttons.count()).toBeGreaterThan(1);
    for (const button of await buttons.all()) {
      // Whole above the reply box, and the topmost thing at its own middle.
      const clear = () =>
        button.evaluate((el) => {
          const r = el.getBoundingClientRect();
          return {
            above: r.bottom <= document.querySelector(".cc")!.getBoundingClientRect().top + 0.5,
            onTop: document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2)?.closest("button") === el,
          };
        });
      await expect.poll(clear, { message: (await button.textContent()) ?? "", timeout: 2000 }).toEqual({ above: true, onTop: true });
    }
  });
}
