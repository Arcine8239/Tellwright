import { expect, test, type Page } from "@playwright/test";
import { MOODS, nib, open, OPENED, REST, say, state } from "./support/agentIcon";

// The floating agent for the design pass: the nib in every mood at the window's resting size, the
// quick select open with a running job, and six frames each of "work", "happy" (the spin and the
// flourish) and "sleep" (lying down). A case FAILS when the thing it is named for isn't on screen, so
// no picture can pass for another; agentIconFit.spec.ts fails if any of them is cut off. Skipped
// unless DESIGN_CAPTURE=1; DESIGN_OUT picks the folder.
test.skip(!process.env.DESIGN_CAPTURE, "set DESIGN_CAPTURE=1 to capture the design-pass screens");
test.use({ viewport: REST, deviceScaleFactor: 2, launchOptions: { args: ["--disable-gpu"] } });

const OUT = process.env.DESIGN_OUT ?? "test-results/design-agent";
const FRAMES = 6;
const BACKDROPS = { light: "#e9edf1", dark: "#1b1f24" } as const;

const RUNNING = {
  running: [{ job: "j1", thread: "t1", title: "Compare three monitors for the desk", step: "Reading prices on the third page", waiting: false }],
  recent: [
    { thread: "t3", title: "Email the table to Sam", status: "needs_you", at: "2026-12-24T13:00:00Z" },
    { thread: "t4", title: "Find the February invoice", status: "done", at: "2026-12-24T10:20:00Z" },
  ],
  waiting: 1,
};

/** The window is see-through; a plain desktop colour stands behind it for the picture. */
const desktop = (page: Page, scheme: "light" | "dark") => page.addStyleTag({ content: `html { background: ${BACKDROPS[scheme]} !important; }` });

/** Six frames over the first `span` ms of the nib's movement; CSS animations are held and stepped. */
async function strip(page: Page, name: string, mood: string, span: number) {
  await expect(nib(page, mood)).toBeVisible();
  const moving = await page.evaluate(
    () => document.getAnimations().filter((a) => (a.effect as KeyframeEffect | null)?.target?.closest(".nib")).length,
  );
  expect(moving, `${name}: nothing on the nib moves`).toBeGreaterThan(0);
  for (let i = 0; i < FRAMES; i++) {
    await page.evaluate((t) => {
      for (const a of document.getAnimations()) {
        a.pause();
        a.currentTime = t;
      }
    }, (span * i) / (FRAMES - 1));
    await expect(nib(page, mood), `${name}: frame ${i + 1}`).toBeVisible();
    await page.screenshot({ path: `${OUT}/op-motion-${name}-${i + 1}.png` });
  }
}

const reach = (mood: string) => MOODS.find((m) => m.mood === mood)!.reach;
const STRIPS = [
  { mood: "work", span: 1500 },
  { mood: "happy", span: 850 },
  { mood: "sleep", span: 1600 },
];

for (const scheme of ["light", "dark"] as const) {
  for (const m of MOODS)
    test(`agent mood ${m.mood} ${scheme}`, async ({ page }) => {
      await m.reach(page, scheme);
      await desktop(page, scheme);
      await expect(nib(page, m.mood)).toBeVisible();
      // "happy" and "nod" are caught on the way through; the others once their entrance is over.
      await page.waitForTimeout(m.mood === "happy" || m.mood === "nod" ? 350 : 1200);
      await expect(nib(page, m.mood)).toBeVisible();
      await page.screenshot({ path: `${OUT}/op-mood-${m.mood}-${scheme}.png` });
    });

  test(`agent quick select with a running job ${scheme}`, async ({ page }) => {
    await open(page, scheme, { agent_quick_read: RUNNING });
    await desktop(page, scheme);
    await say(page, state("busy").state);
    await page.getByRole("button", { name: /^Agent/ }).click();
    // As the core does: the window grows once the quick select opens.
    await page.setViewportSize(OPENED);
    const quick = page.locator(".agent-quick");
    await expect(quick).toBeVisible();
    await expect(quick.getByText("Compare three monitors for the desk")).toBeInViewport({ ratio: 1 });
    await expect(quick.getByText("Reading prices on the third page")).toBeInViewport({ ratio: 1 });
    await page.waitForTimeout(700);
    await page.screenshot({ path: `${OUT}/op-quick-running-${scheme}.png` });
  });

  for (const s of STRIPS)
    test(`agent motion strip ${s.mood} ${scheme}`, async ({ page }) => {
      await reach(s.mood)(page, scheme);
      await desktop(page, scheme);
      await strip(page, `${s.mood}-${scheme}`, s.mood, s.span);
    });
}
