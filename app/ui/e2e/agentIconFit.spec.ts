import { expect, test, type Page } from "@playwright/test";
import { emit, MOODS, nib, open, REST } from "./support/agentIcon";

// The icon window is only 240x220 at rest, so whatever the character does has to stay inside it:
// every mood, the spin, the lying down, the flourish, the ink while it is carried and the squash
// when it is let go, in each of the four corners the window can hold it in.
test.use({ viewport: REST });

const CORNERS = [
  { right: true, bottom: true },
  { right: false, bottom: true },
  { right: true, bottom: false },
  { right: false, bottom: false },
];

/** Steps the character's animations through two seconds and lists what leaves the window. */
const cutOff = (page: Page) =>
  page.evaluate(() => {
    const root = document.querySelector(".agent-icon-anchor")!;
    const moving = document.getAnimations().filter((a) => root.contains((a.effect as KeyframeEffect).target));
    const cut = new Set<string>();
    for (let t = 0; t <= 2000; t += 50) {
      for (const a of moving) {
        a.pause();
        a.currentTime = t;
      }
      for (const el of root.querySelectorAll("path, circle, ellipse, rect, text, .agent-icon__badge, .agent-icon__dots i")) {
        let seen = 1;
        for (let n: Element | null = el; n && n !== root; n = n.parentElement) seen *= Number(getComputedStyle(n).opacity);
        const r = el.getBoundingClientRect();
        if (seen < 0.05 || (!r.width && !r.height)) continue;
        const style = getComputedStyle(el);
        const ctm = (el as Partial<SVGGraphicsElement>).getScreenCTM?.();
        const edge = ctm && style.stroke !== "none" ? (parseFloat(style.strokeWidth) * Math.hypot(ctm.a, ctm.b)) / 2 : 0;
        const [l, top, right, bottom] = [r.left - edge, r.top - edge, r.right + edge, r.bottom + edge];
        if (l < 0 || top < 0 || right > innerWidth || bottom > innerHeight)
          cut.add(`${el.getAttribute("class") ?? el.tagName}: ${Math.round(l)},${Math.round(top)} to ${Math.round(right)},${Math.round(bottom)}`);
      }
    }
    return { cut: [...cut].slice(0, 8), moving: moving.length };
  });

const corner = (c: (typeof CORNERS)[number]) => `${c.bottom ? "bottom" : "top"} ${c.right ? "right" : "left"}`;
const place = async (page: Page, c: (typeof CORNERS)[number], dropped = false) => {
  await emit(page, "agent-icon-anchor", { ...c, dropped, still: false });
  await expect(page.locator(".agent-icon-window")).toHaveAttribute("data-x", c.right ? "right" : "left");
};

for (const c of CORNERS) {
  for (const m of MOODS)
    test(`nothing of the ${m.mood} nib is cut off in the ${corner(c)} corner`, async ({ page }) => {
      await m.reach(page, "light");
      await place(page, c);
      await expect(nib(page, m.mood)).toBeVisible();
      const got = await cutOff(page);
      if (m.moves) expect(got.moving, "nothing moved, so the extremes were not looked at").toBeGreaterThan(0);
      expect(got.cut).toEqual([]);
    });

  test(`nothing is cut off while it is carried or let go in the ${corner(c)} corner`, async ({ page }) => {
    await open(page, "light");
    await place(page, c, true);
    const released = await cutOff(page);
    expect(released.moving).toBeGreaterThan(0);
    expect(released.cut).toEqual([]);

    const button = page.getByRole("button", { name: /^Agent/ });
    await button.dispatchEvent("pointerdown", { button: 0, buttons: 1, screenX: 0, screenY: 0 });
    await button.dispatchEvent("pointermove", { buttons: 1, screenX: 40, screenY: 0 });
    await expect(page.locator(".agent-icon__dots")).toHaveCount(1);
    const carried = await cutOff(page);
    expect(carried.moving).toBeGreaterThan(0);
    expect(carried.cut).toEqual([]);
  });
}
