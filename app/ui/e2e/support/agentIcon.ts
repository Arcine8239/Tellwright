import { expect, type Page } from "@playwright/test";
import { mockTauri, type Responses } from "./tauri";

// The floating agent's page, brought into each of its moods, for the fit test and the captures.

/** The window the core gives the page at rest, and with the quick select open (agent::icon). */
export const REST = { width: 240, height: 220 };
export const OPENED = { width: 420, height: 600 };

export const NOTHING = { running: [], recent: [], waiting: 0 };
export const state = (name: string, badge = 0, detail: string | null = null) => ({ state: name, badge, detail });
export const nib = (page: Page, mood: string) => page.locator(`.nib[data-mood="${mood}"]`);

export async function open(page: Page, scheme: "light" | "dark", responses: Responses = {}) {
  await page.emulateMedia({ colorScheme: scheme });
  await mockTauri(page, { agent_state: state("idle"), agent_quick_read: NOTHING, ...responses }, "agent-icon");
  await page.goto("/agent-icon.html");
  await expect(page.getByRole("button", { name: /^Agent/ })).toBeVisible();
  await page.waitForFunction(() => {
    const l = (window as unknown as { __mock: { listeners: Record<string, number[]> } }).__mock.listeners;
    return !!l["agent"]?.length && !!l["agent-mic"]?.length && !!l["agent-icon-anchor"]?.length;
  });
}

export const emit = (page: Page, event: string, payload: unknown) =>
  page.evaluate(([e, p]) => (window as unknown as { __emit: (e: unknown, p: unknown) => void }).__emit(e, p), [event, payload] as const);
export const say = (page: Page, name: string, badge = 0, detail: string | null = null) =>
  emit(page, "agent", { type: "State", ...state(name, badge, detail) });

/**
 * A finish, as the core says it: busy, then idle. The page's clock is stopped first, so the short
 * "happy" or "nod" stays up while it is looked at. Needs `page.clock.install()` before `open`.
 */
async function finish(page: Page) {
  await page.clock.pauseAt(Date.now() + 30_000);
  await say(page, "busy");
  await expect(nib(page, "work")).toBeVisible();
  await say(page, "idle");
}

export type Reach = (page: Page, scheme: "light" | "dark") => Promise<void>;
const finished =
  (clean: boolean): Reach =>
  async (page, scheme) => {
    await page.clock.install();
    await open(page, scheme, { agent_quick_read: { ...NOTHING, clean_end: clean } });
    await finish(page);
  };
const after =
  (then: (page: Page) => Promise<unknown>): Reach =>
  async (page, scheme) => {
    await open(page, scheme);
    await then(page);
  };

export const MOODS: { mood: string; moves: boolean; reach: Reach }[] = [
  { mood: "idle", moves: false, reach: after(async () => {}) },
  {
    mood: "sleep",
    moves: true,
    reach: async (page, scheme) => {
      await page.clock.install();
      await open(page, scheme);
      await page.clock.fastForward(121_000);
    },
  },
  { mood: "work", moves: true, reach: after((p) => say(p, "busy")) },
  { mood: "ask", moves: false, reach: after((p) => say(p, "waiting", 14)) },
  { mood: "happy", moves: true, reach: finished(true) },
  { mood: "nod", moves: true, reach: finished(false) },
  { mood: "oops", moves: false, reach: after((p) => say(p, "error", 0, "BrowserOS isn't reachable.")) },
  { mood: "talk", moves: false, reach: after((p) => emit(p, "agent-mic", 0.2)) },
];
