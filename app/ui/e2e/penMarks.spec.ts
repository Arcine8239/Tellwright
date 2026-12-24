// The title underline, measured where it is laid out: once drawn it is as wide as its title's last
// line and ends above the line under it.
import { expect, test, type Locator } from "@playwright/test";
import { baseState, mockIpc, openMeetings } from "./support/meetingsMock";

const drawn = (title: Locator) =>
  title.evaluate((el) => {
    const svg = el.querySelector("svg.w-swash")!;
    for (const a of svg.getAnimations()) a.finish();
    const words = document.createRange();
    words.selectNodeContents(el.firstChild!);
    const lines = [...words.getClientRects()];
    const last = lines[lines.length - 1]!;
    const stroke = svg.querySelector("path")!.getBoundingClientRect();
    // What is under the title need not be its sibling: the nearest box that starts below its middle.
    const head = el.closest("h1")!;
    const box = head.getBoundingClientRect();
    const tops = [...document.querySelectorAll('[data-testid="page"] *')]
      .filter((n) => !head.contains(n) && !n.contains(head))
      .map((n) => n.getBoundingClientRect())
      .filter((r) => r.width > 0 && r.height > 0 && r.top >= box.top + box.height / 2 && r.left < box.right && r.right > box.left)
      .map((r) => r.top);
    return {
      lines: lines.length,
      line: last.width,
      stroke: stroke.width,
      start: stroke.left - last.left,
      clip: getComputedStyle(svg).clipPath,
      // The path's box leaves out half the 9px stroke.
      gap: tops.length ? Math.min(...tops) - (stroke.bottom + 4.5) : null,
    };
  });

test.beforeEach(async ({ page }) => {
  await mockIpc(page, baseState());
  await openMeetings(page);
  await expect(page.locator(".w-pen-title .w-swash").first()).toBeVisible();
});

test("the underline ends as wide as its title and clear of the line under it", async ({ page }) => {
  const at = await drawn(page.locator(".w-pen-title").first());
  // Nothing is clipped away at the end of the reveal.
  // The browser may write the finished right edge as calc(0% - 12px).
  expect(at.clip.replace("calc(0% - 12px)", "-12px")).toMatch(/^inset\(-12px( -12px -12px -12px)?\)$/);
  expect(Math.abs(at.stroke - at.line)).toBeLessThanOrEqual(14);
  expect(at.gap).not.toBeNull();
  expect(at.gap!).toBeGreaterThanOrEqual(14);
});

test("under a title on two lines or more the underline follows the last line", async ({ page }) => {
  const title = page.locator(".w-pen-title").first();
  await title.evaluate((el) => {
    el.firstChild!.textContent = "A title long enough to wrap, and then end";
    (el as HTMLElement).style.width = "300px";
  });
  await expect.poll(async () => {
    const at = await drawn(title);
    return at.lines > 1 && Math.abs(at.stroke - at.line) <= 14 && Math.abs(at.start) <= 8;
  }).toBe(true);
});
