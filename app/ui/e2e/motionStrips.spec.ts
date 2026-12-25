import { expect, test, type Page } from "@playwright/test";
import { openMeetings, mockIpc } from "./support/meetingsMock";
import { menuPill } from "./support/menu";
import { richMeetings } from "./support/richMeetings";
import { mockTauri } from "./support/tauri";

// Motion strips: six frames of each movement, light and dark. CSS animations and transitions are held
// and stepped through, so a slow machine takes the same pictures; what script moves (the wave, the
// character) goes on between frames. Capture only. Skipped unless DESIGN_CAPTURE=1; DESIGN_OUT picks the folder.
test.skip(!process.env.DESIGN_CAPTURE, "set DESIGN_CAPTURE=1 to capture the motion strips");

const OUT = process.env.DESIGN_OUT ?? "test-results/motion-strips";
const FRAMES = 6;

type Clip = { x: number; y: number; width: number; height: number };

/** `start` sets the movement off; the six frames cover its first `span` milliseconds. */
async function strip(page: Page, name: string, span: number, start: () => Promise<unknown>, clip?: Clip) {
  await start();
  for (let i = 0; i < FRAMES; i++) {
    await page.evaluate((t) => {
      for (const a of document.getAnimations()) {
        a.pause();
        a.currentTime = t;
      }
    }, (span * i) / (FRAMES - 1));
    await page.screenshot({ path: `${OUT}/motion-${name}-${i + 1}.png`, clip });
    await page.waitForTimeout(60);
  }
  await page.evaluate(() => document.getAnimations().forEach((a) => a.play()));
}

type Ev = { type: string } & Record<string, unknown>;

async function emit(page: Page, event: string, ...payloads: Ev[]) {
  await page.evaluate(
    async ([name, list]) => {
      const w = window as unknown as Record<string, unknown> & { __mock: { listeners: Record<string, number[]> } };
      for (const payload of list as Ev[]) {
        for (const id of w.__mock.listeners[name as string] ?? [])
          (w[`_${id}`] as (e: unknown) => void)?.({ event: name, id: 0, payload });
        // Each event is drawn before the next, as from the core.
        await new Promise((done) => requestAnimationFrame(() => done(null)));
      }
    },
    [event, payloads] as const,
  );
}

const listening = (page: Page, event: string) =>
  page.waitForFunction(
    (name) => ((window as unknown as { __mock: { listeners: Record<string, number[]> } }).__mock.listeners[name] ?? []).length > 0,
    event,
  );

const SHOW: Ev = { type: "Show", placement: "over", rect: { x: 0, y: 0, width: 600, height: 80 } };
const WORDS: Ev = { type: "Live", done: "dear alex", partial: " could we" };
const LONG = "so the plan for Friday is that we go through the draft together and then decide what still needs work. ".repeat(6);
const DRAFT: Ev[] = [{ type: "DraftChunk", text: "Dear Ms Lee, could we meet on Friday?" }, { type: "DraftDone" }];

/** `before` is already on screen; `then` is what moves; `want` must be there after, or the strip fails. */
const OVERLAY: { name: string; before: Ev[]; then: Ev[]; want: string; span: number }[] = [
  { name: "overlay-appear", before: [], then: [SHOW], want: ".wo-capsule", span: 500 },
  { name: "overlay-listening", before: [], then: [SHOW], want: ".wo-capsule", span: 2000 },
  { name: "overlay-first-words", before: [SHOW], then: [WORDS], want: '[data-testid="overlay-live"]', span: 500 },
  { name: "overlay-writing", before: [SHOW, WORDS], then: [{ type: "Loading" }], want: ".wo-nib", span: 2000 },
  { name: "overlay-ready", before: [SHOW, WORDS, { type: "Loading" }], then: DRAFT, want: '[data-testid="overlay-draft"]', span: 500 },
  { name: "overlay-inserted", before: [SHOW, ...DRAFT], then: [{ type: "Inserted", via: "pasted" }], want: ".wo-drop", span: 420 },
  { name: "overlay-long-text", before: [SHOW, WORDS], then: [{ type: "Live", done: LONG, partial: "and then" }], want: '[data-testid="overlay-live"]', span: 500 },
  { name: "overlay-paste-failed", before: [SHOW, ...DRAFT], then: [{ type: "Inserted", via: "clipboard" }], want: '[data-testid="overlay-copied"]', span: 500 },
  { name: "overlay-comment", before: [SHOW, ...DRAFT], then: [{ type: "Commenting", on: true }, { type: "CommentText", text: "make it shorter" }], want: ".wo-comment", span: 500 },
  { name: "overlay-learned", before: [SHOW], then: [{ type: "Learned", id: 7, text: "Oriven", heard: "Orivan", active: true, ask_after_paste: false }], want: '[data-testid="overlay-learned"]', span: 500 },
  { name: "overlay-call-card", before: [], then: [{ type: "CallPrompt", app: { id: "zoom", display: "Zoom" } }], want: '[data-testid="overlay-call-prompt"]', span: 500 },
];

/** `says` is the icon's name in that state: the strip fails if the character never got it. */
const AGENT: { name: string; state: Ev; span: number; says: RegExp }[] = [
  { name: "agent-idle", state: { type: "State", state: "idle", badge: 0 }, span: 1600, says: /idle/ },
  { name: "agent-working", state: { type: "State", state: "busy", badge: 0 }, span: 1500, says: /working/ },
  { name: "agent-waiting", state: { type: "State", state: "waiting", badge: 2 }, span: 1500, says: /2 requests/ },
];

for (const scheme of ["light", "dark"] as const) {
  test(`motion strips: overlay ${scheme}`, async ({ page }) => {
    test.setTimeout(180_000);
    await page.setViewportSize({ width: 640, height: 420 });
    await page.emulateMedia({ colorScheme: scheme });
    for (const s of OVERLAY) {
      await page.goto("about:blank");
      await mockTauri(page, {}, "overlay");
      await page.goto("/overlay.html");
      await listening(page, "overlay");
      if (s.before.length) await emit(page, "overlay", ...s.before);
      await page.waitForTimeout(700);
      // The falling card takes itself away after 420 ms, before six frames are taken: keep it for the pictures.
      await page.evaluate(() => {
        const remove = Element.prototype.remove;
        Element.prototype.remove = function (this: Element) {
          if (!this.classList.contains("wo-drop")) remove.call(this);
        };
      });
      await strip(page, `${s.name}-${scheme}`, s.span, () => emit(page, "overlay", ...s.then));
      await expect(page.locator(s.want).first(), s.name).toBeVisible();
    }
  });

  test(`motion strips: menu ${scheme}`, async ({ page }) => {
    test.setTimeout(90_000);
    await page.setViewportSize({ width: 1040, height: 720 });
    await page.emulateMedia({ colorScheme: scheme });
    await mockTauri(page, { work_mode_get: true });
    await page.goto("/");
    await page.waitForTimeout(700);
    // The pill itself: openMenu waits for the box to finish growing, and this films the growing.
    await strip(page, `menu-open-${scheme}`, 550, () => menuPill(page).click());
    await expect(page.getByRole("navigation", { name: "Sections" })).toBeVisible();
  });

  test(`motion strips: agent character ${scheme}`, async ({ page }) => {
    test.setTimeout(90_000);
    await page.setViewportSize({ width: 360, height: 360 });
    await page.emulateMedia({ colorScheme: scheme });
    await mockTauri(page, { agent_state: { state: "idle", badge: 0 } }, "agent-icon");
    await page.goto("/agent-icon.html");
    await expect(page.getByRole("button", { name: /^Agent/ })).toBeVisible();
    await listening(page, "agent");
    for (const s of AGENT) {
      await strip(page, `${s.name}-${scheme}`, s.span, () => emit(page, "agent", s.state));
      await expect(page.getByRole("button", { name: /^Agent/ }), s.name).toHaveAccessibleName(s.says);
    }
  });

  test(`motion strips: task tick ${scheme}`, async ({ page }) => {
    test.setTimeout(90_000);
    await page.setViewportSize({ width: 1040, height: 720 });
    await page.emulateMedia({ colorScheme: scheme });
    await mockIpc(page, richMeetings());
    await openMeetings(page);
    await page.getByRole("navigation", { name: "Your meetings" }).getByRole("button", { name: /Launch readiness/ }).click();
    const box = page.locator(".meeting-tasks input:not(:checked)").first();
    await box.scrollIntoViewIfNeeded();
    await page.waitForTimeout(500);
    const at = (await box.boundingBox())!;
    const clip = { x: Math.max(0, at.x - 30), y: Math.max(0, at.y - 40), width: 360, height: 100 };
    const done = page.locator(".meeting-tasks__tick");
    const before = await done.count();
    await strip(page, `task-tick-${scheme}`, 450, () => box.click(), clip);
    await expect(done).toHaveCount(before + 1);
  });
}
