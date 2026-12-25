import { expect, test, type Page } from "@playwright/test";

// The dictation overlay (t6 D1-OVERLAY) against the Vite dev server with Tauri's IPC mocked.
// The mock records every command the page invokes (`__calls`) and every event it emits
// (`__emitted`), and keeps the page's listeners so a test can fire core events at it.
test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => {
    const w = window as unknown as Record<string, unknown> & {
      __calls: { cmd: string; args: unknown }[];
      __emitted: { event: string; payload: unknown }[];
      __handlers: Record<string, number[]>;
      __fail: Record<string, string>;
      __hang: Record<string, boolean>;
      __ready: { listening: number }[];
    };
    let nextId = 1;
    w.__calls = [];
    w.__emitted = [];
    w.__handlers = {};
    w.__fail = {};
    w.__hang = {};
    w.__ready = [];
    w.__TAURI_OS_PLUGIN_INTERNALS__ = {
      platform: "windows",
      os_type: "windows",
      family: "windows",
      arch: "x86_64",
      eol: "\r\n",
      version: "10.0.26200",
      exe_extension: "exe",
    };
    w.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} };
    w.__TAURI_INTERNALS__ = {
      metadata: {
        currentWindow: { label: "overlay" },
        currentWebview: { windowLabel: "overlay", label: "overlay" },
      },
      transformCallback: (cb: unknown) => {
        const id = nextId++;
        w[`_${id}`] = cb;
        return id;
      },
      unregisterCallback: () => {},
      convertFileSrc: (path: string) => path,
      invoke: async (cmd: string, args: Record<string, unknown> = {}) => {
        if (cmd === "plugin:event|listen") {
          const event = args.event as string;
          (w.__handlers[event] ??= []).push(args.handler as number);
          return args.handler;
        }
        if (cmd === "plugin:event|unlisten") {
          // StrictMode mounts twice in dev: the first listener is removed and must stop receiving.
          const list = w.__handlers[args.event as string] ?? [];
          w.__handlers[args.event as string] = list.filter((id) => id !== args.eventId);
          return null;
        }
        if (cmd === "plugin:event|emit") {
          w.__emitted.push({ event: args.event as string, payload: args.payload });
          return null;
        }
        if (cmd === "plugin:clipboard-manager|write_text") {
          (w as Record<string, unknown>).__clip = (args as { text: string }).text;
          return null;
        }
        if (cmd.startsWith("plugin:")) return null;
        if (cmd === "get_app_settings") return { onboarding_completed: true, bindings: {} };
        // The pill's key hints read the user's keybinds; not one of the overlay's own commands.
        if (cmd === "get_keybinds") {
          return [
            { action: "dictation", binding: "ctrl+shift+d" },
            { action: "agent", binding: "ctrl+alt+a" },
          ];
        }
        // t6-21's handshake: recorded on its own with how many overlay listeners were in place, so
        // __calls keeps only the commands the overlay sends for the user.
        if (cmd === "overlay_ready") {
          w.__ready.push({ listening: (w.__handlers.overlay ?? []).length });
          return null;
        }
        // Where the features run; a test sets window.__config, else it is unknown and nothing is said.
        if (cmd === "get_ai_config") return (w as Record<string, unknown>).__config ?? null;
        w.__calls.push({ cmd, args });
        if (w.__fail[cmd]) throw w.__fail[cmd];
        if (w.__hang[cmd]) return new Promise(() => {});
        return null;
      },
    };
  });
  await page.goto("/overlay.html");
  await page.waitForFunction(() => {
    const w = window as unknown as { __handlers: Record<string, number[]> };
    return (w.__handlers.overlay ?? []).length > 0;
  });
});

type Ev = Record<string, unknown> & { type: string };

// t6-21: the core holds a new page's events (the work prompt among them) until the page says it's
// listening. Each overlay_ready comes after an overlay listener is registered. vite dev runs StrictMode,
// which mounts the effect twice, so two calls here; the production build calls it once
// (src/overlay/overlayReady.dom.test.tsx).
test("says overlay_ready only once it listens for overlay events", async ({ page }) => {
  const ready = () =>
    page.evaluate(() => (window as unknown as { __ready: { listening: number }[] }).__ready);
  await expect.poll(async () => (await ready()).length).toBeGreaterThan(0);
  const all = await ready();
  expect(all.length).toBeLessThanOrEqual(2);
  for (const r of all) expect(r.listening).toBeGreaterThan(0);
});

async function fire(page: Page, ...evs: Ev[]) {
  await page.evaluate((list) => {
    const w = window as unknown as Record<string, unknown> & { __handlers: Record<string, number[]> };
    for (const payload of list) {
      for (const id of w.__handlers.overlay ?? []) {
        (w[`_${id}`] as (e: unknown) => void)({ event: "overlay", id: 0, payload });
      }
    }
  }, evs);
}

const calls = (page: Page) =>
  page.evaluate(() => (window as unknown as { __calls: { cmd: string; args: unknown }[] }).__calls);

const lastRects = (page: Page) =>
  page.evaluate(() => {
    const w = window as unknown as { __emitted: { event: string; payload: { rects: unknown[] } }[] };
    const all = w.__emitted.filter((e) => e.event === "overlay-rects");
    return all.length ? all[all.length - 1].payload.rects : null;
  });

// The rects an overlay sends once its layout has settled. getBoundingClientRect includes the enter
// glide's translateY, so a rect sent mid-glide sits a few px low; the overlay re-sends on
// animationend (synchronously). Wait until no finite animation or transition is running (the
// caret blinks forever and the wave bars never move a button, so both are ignored), let the
// animationend frame pass, then read. Exact values, no tolerance (vf-84 flake, rule 11). The glide
// plays when the stack first mounts; a second Show leaves .wo-stack mounted and replays nothing, so
// a wait after one is only a guard (t6-vf-140).
async function settledRects(page: Page) {
  await page.waitForFunction(() =>
    document.getAnimations().every((a) => {
      const target = (a.effect as KeyframeEffect | null)?.target;
      if (target instanceof Element && target.closest(".w-wave")) return true;
      if (a.effect?.getTiming().iterations === Infinity) return true;
      return a.playState !== "running";
    }),
  );
  await page.evaluate(() => new Promise<void>((r) => requestAnimationFrame(() => requestAnimationFrame(() => r()))));
  return lastRects(page);
}

const SHOW: Ev = { type: "Show", placement: "over", rect: { x: 0, y: 0, width: 600, height: 80 } };
const DRAFT: Ev[] = [
  { type: "DraftChunk", text: "Dear Alex, " },
  { type: "DraftChunk", text: "could we meet on Friday?" },
  { type: "DraftDone" },
];

// The app is English only (d179); the longest places we ship are two online services at once.
test("at 520 px the place is named in full and the keys stay whole", async ({ page }) => {
  await page.setViewportSize({ width: 520, height: 420 });
  await page.evaluate(() => {
    const away = (feature: string, name: string) => ({ feature, choice: { source: "online" }, runs_on: { local: false, name } });
    (window as unknown as { __config: unknown }).__config = {
      features: [away("final_speech", "Google Gemini"), away("writing", "OpenRouter")],
    };
  });
  await fire(page, SHOW, { type: "Live", done: "dear alex", partial: "" });
  const where = page.getByTestId("overlay-where");
  await expect(where).toHaveText("Goes to Google Gemini, OpenRouter");
  for (const part of [where, page.locator(".wo-pill .wo-hint").first(), page.locator(".wo-pill .wo-hint").last()]) {
    expect(await part.evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(true);
    const box = (await part.boundingBox())!;
    expect(box.x + box.width).toBeLessThanOrEqual(520);
  }
});

test("first word to accept calls accept_draft", async ({ page }) => {
  await fire(page, SHOW, { type: "Mode", label: "email" }, { type: "Live", done: "dear alex", partial: " can we" });
  await expect(page.getByTestId("overlay-mode")).toHaveText("Email");
  await expect(page.getByTestId("overlay-live")).toHaveText("dear alex can we");
  await fire(page, ...DRAFT);
  await expect(page.getByTestId("overlay-draft")).toHaveText("Dear Alex, could we meet on Friday?");
  await page.getByRole("button", { name: "Accept" }).click();
  expect(await calls(page)).toEqual([{ cmd: "accept_draft", args: {} }]);
});

test("discarding the draft calls cancel", async ({ page }) => {
  await fire(page, SHOW, ...DRAFT);
  await page.getByRole("button", { name: "Discard" }).click();
  expect((await calls(page)).map((c) => c.cmd)).toEqual(["cancel"]);
});

test("the comment path calls submit_comment with the typed text", async ({ page }) => {
  await fire(page, SHOW, ...DRAFT);
  await page.getByRole("button", { name: "Comment" }).click();
  expect((await calls(page)).map((c) => c.cmd)).toEqual(["start_comment"]);
  await fire(page, { type: "Commenting", on: true });
  const box = page.getByRole("textbox", { name: "What should change?" });
  await expect(box).toBeFocused();
  await box.fill("make it more formal");
  await box.press("Enter");
  expect((await calls(page)).at(-1)).toEqual({ cmd: "submit_comment", args: { text: "make it more formal" } });
});

test("a spoken comment fills the comment input", async ({ page }) => {
  await fire(page, SHOW, ...DRAFT, { type: "Commenting", on: true }, { type: "CommentText", text: "shorter please" });
  await expect(page.getByRole("textbox", { name: "What should change?" })).toHaveValue("shorter please");
});

test("accept and comment wait for the draft to finish", async ({ page }) => {
  await fire(page, SHOW, { type: "DraftChunk", text: "Dear" });
  await expect(page.getByRole("button", { name: "Accept" })).toBeDisabled();
  await expect(page.getByRole("button", { name: "Comment" })).toBeDisabled();
});

test("loading offers inserting the plain transcript", async ({ page }) => {
  await fire(page, SHOW, { type: "Live", done: "hello", partial: "" }, { type: "Loading" });
  await page.getByRole("button", { name: "Insert as I said it" }).click();
  expect((await calls(page)).map((c) => c.cmd)).toEqual(["accept_plain"]);
});

test("the work-mode prompt answers yes and no", async ({ page }) => {
  await fire(page, { type: "WorkPrompt", feature: "dictation" });
  // Also announced in the screen-reader status line; the visible copy is the paragraph.
  await expect(page.getByRole("paragraph").filter({ hasText: "Work mode is off. Turn it on?" })).toBeVisible();
  await page.getByRole("button", { name: "Turn on work mode" }).click();
  await fire(page, { type: "WorkPrompt", feature: "dictation" });
  await page.getByRole("button", { name: "Not now" }).click();
  expect(await calls(page)).toEqual([
    { cmd: "answer_work_prompt", args: { yes: true } },
    { cmd: "answer_work_prompt", args: { yes: false } },
  ]);
});

// Flow F2: a real pointer on the card as it appears, with no wait for it to settle.
const yes = { cmd: "answer_work_prompt", args: { yes: true } };
const turnOn = (page: Page) => page.getByRole("button", { name: "Turn on work mode" });
const cardText = (page: Page, text: string) => page.getByRole("paragraph").filter({ hasText: text });
const TURNING_ON = "Turning on work mode…";
const DID_NOT = "Couldn't turn on work mode. Try again, or turn it on from the tray.";

for (const ms of [0, 100, 500]) {
  test(`a click ${ms} ms after the work-mode card appears sends the answer`, async ({ page }) => {
    await fire(page, { type: "WorkPrompt", feature: "dictation" });
    await page.waitForTimeout(ms);
    const box = (await turnOn(page).boundingBox())!;
    await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
    await expect.poll(() => calls(page)).toEqual([yes]);
    await expect(cardText(page, TURNING_ON)).toBeVisible();
  });
}

// A real mouse: the core lets clicks through everywhere but the reported rects, so once the card has
// finished appearing they must be where its buttons are.
test("the work-mode card's buttons are the reported clickable areas once it has appeared", async ({ page }) => {
  await fire(page, { type: "WorkPrompt", feature: "dictation" });
  const boxes = async () => {
    const all = await Promise.all(["Not now", "Turn on work mode"].map((name) => page.getByRole("button", { name }).boundingBox()));
    return all.map((b) => [b!.x, b!.y, b!.width, b!.height].map(Math.round));
  };
  await expect
    .poll(async () => {
      const held = (await lastRects(page)) as { x: number; y: number; width: number; height: number }[] | null;
      const shown = await boxes();
      // Within 2 px: the reported areas are whole physical pixels around the box.
      return held?.length === shown.length && held.every((r, i) => [r.x, r.y, r.width, r.height].every((v, k) => Math.abs(v - shown[i]![k]!) <= 2));
    })
    .toBe(true);
});

// The card glides and grows in. A click while it moves must not fall through to the app behind, so
// the first areas reported already cover where the buttons end up.
test("the work-mode card's first reported areas cover its buttons' final places", async ({ page }) => {
  // Once before, so the font is loaded: its own late report is not the one looked at.
  await fire(page, { type: "WorkPrompt", feature: "dictation" });
  await page.waitForTimeout(1500);
  await fire(page, { type: "Hide" });
  await page.waitForTimeout(800);
  await page.evaluate(() => ((window as unknown as { __emitted: unknown[] }).__emitted.length = 0));
  await fire(page, { type: "WorkPrompt", feature: "dictation" });
  await page.waitForTimeout(1500);
  type Box = { x: number; y: number; width: number; height: number };
  const first = await page.evaluate(() => {
    const w = window as unknown as { __emitted: { event: string; payload: { rects: unknown[] } }[] };
    return w.__emitted.find((e) => e.event === "overlay-rects" && e.payload.rects.length > 0)?.payload.rects;
  });
  for (const [i, name] of ["Not now", "Turn on work mode"].entries()) {
    const at = (await page.getByRole("button", { name }).boundingBox())!;
    const held = (first as Box[])[i]!;
    expect(held.x).toBeLessThanOrEqual(at.x + 2);
    expect(held.y).toBeLessThanOrEqual(at.y + 2);
    expect(held.x + held.width).toBeGreaterThanOrEqual(at.x + at.width - 2);
    expect(held.y + held.height).toBeGreaterThanOrEqual(at.y + at.height - 2);
    // Reported while it was still moving: where it was drawn then is taken too.
    expect(held.height).toBeGreaterThan(at.height + 2);
  }
});

test("Enter on the work-mode card sends the answer", async ({ page }) => {
  await fire(page, { type: "WorkPrompt", feature: "dictation" });
  await page.keyboard.press("Enter");
  await expect.poll(() => calls(page)).toEqual([yes]);
  await expect(cardText(page, TURNING_ON)).toBeVisible();
});

test("a work-mode answer that fails says so and offers the button again", async ({ page }) => {
  await page.evaluate(() => ((window as unknown as { __fail: Record<string, string> }).__fail.answer_work_prompt = "no"));
  await fire(page, { type: "WorkPrompt", feature: "dictation" });
  await turnOn(page).click();
  await expect(cardText(page, DID_NOT)).toBeVisible();
  await expect(turnOn(page)).toBeEnabled();
});

test("a work-mode answer that never comes says so after 5 s and offers the button again", async ({ page }) => {
  await page.evaluate(() => ((window as unknown as { __hang: Record<string, boolean> }).__hang.answer_work_prompt = true));
  await fire(page, { type: "WorkPrompt", feature: "dictation" });
  await turnOn(page).click();
  await expect(cardText(page, TURNING_ON)).toBeVisible();
  await expect(cardText(page, DID_NOT)).toBeVisible({ timeout: 8000 });
  await expect(turnOn(page)).toBeEnabled();
});

test("context (hey whisper) shows apart from dictation, then pulses back", async ({ page }) => {
  await fire(page, SHOW, { type: "Live", done: "hi", partial: "" }, { type: "ContextStart" }, { type: "Context", text: "this note is for my landlord" });
  await expect(page.getByTestId("overlay-context")).toHaveText("this note is for my landlord");
  await expect(page.getByTestId("overlay-live")).toHaveCount(0);
  await fire(page, { type: "ContextConfirmed" });
  await expect(page.getByTestId("overlay-live")).toHaveText("hi");
  await expect(page.getByTestId("overlay-root")).toHaveAttribute("data-pulse", "1");
  await expect(page.locator('[data-pulsing="true"]')).toHaveCount(1);
  await expect(page.getByRole("status")).toHaveText("Context added");
});

test("the agent view is labelled as the agent, not dictation", async ({ page }) => {
  await fire(page, { type: "AgentStart" }, { type: "AgentText", text: "start a ten minute timer" });
  await expect(page.getByTestId("overlay-agent")).toContainText("start a ten minute timer");
  await expect(page.getByTestId("overlay-root")).toHaveAttribute("data-view", "agent");
  await fire(page, { type: "AgentSent" });
  await expect(page.getByRole("status")).toContainText("Sent");
});

test("an error is announced and closing it cancels", async ({ page }) => {
  await fire(page, SHOW, { type: "Error", message: "Microphone not found" });
  await expect(page.getByRole("alert")).toContainText("Microphone not found");
  await expect(page.getByRole("alert")).toContainText("Nothing was typed into the box.");
  await page.getByRole("button", { name: "Close" }).click();
  expect((await calls(page)).map((c) => c.cmd)).toEqual(["cancel"]);
});

// d192: while a take is up, Escape is the core's (overlay_esc), as the Enter hook's is: it asks for a
// second Esc on a long take instead of cancelling at once.
test("keyboard: Enter accepts a finished draft, Escape goes to the core", async ({ page }) => {
  await fire(page, SHOW, ...DRAFT);
  await page.keyboard.press("Enter");
  await page.keyboard.press("Escape");
  expect((await calls(page)).map((c) => c.cmd)).toEqual(["accept_draft", "overlay_esc"]);
});

test("reports clickable rects to the core, and none once hidden", async ({ page }) => {
  await fire(page, SHOW, ...DRAFT);
  // The draft box (t10 W5: fixed by typing), Discard, Comment, Accept (Use my words instead shows
  // only on a flagged draft).
  await expect.poll(() => lastRects(page).then((r) => r?.length)).toBe(4);
  await fire(page, { type: "Hide" });
  await expect.poll(() => lastRects(page)).toEqual([]);
});

test("a long draft scrolls instead of overflowing the screen", async ({ page }) => {
  await fire(page, { type: "Show", placement: "centered" }, { type: "DraftChunk", text: "word ".repeat(2000) }, { type: "DraftDone" });
  const draft = page.getByTestId("overlay-draft");
  const fits = await draft.evaluate((el) => el.getBoundingClientRect().bottom <= window.innerHeight);
  expect(fits).toBe(true);
  // With no text box the main button only copies, and says so.
  await expect(page.getByRole("button", { name: "Copy", exact: true })).toBeInViewport();
});

test("the target ring is drawn only over a text box", async ({ page }) => {
  await fire(page, SHOW);
  await expect(page.locator(".w-target-ring")).toHaveCount(1);
  await fire(page, { type: "Show", placement: "none" });
  await expect(page.locator(".w-target-ring")).toHaveCount(0);
});

test("no text box: says accepting copies the draft", async ({ page }) => {
  await fire(page, { type: "Show", placement: "centered" });
  await expect(page.getByText("No text box here.")).toBeVisible();
  await fire(page, { type: "Show", placement: "none" });
  await expect(page.getByText("No text box here.")).toHaveCount(0);
});

test("the pill shows the user's own dictation keybind", async ({ page }) => {
  // The keys come with the first words; before them the capsule holds only the line.
  // The keybind stands on the pill only when it is the way to act: with the key hook off.
  await fire(page, SHOW, { type: "Mode", label: "email" }, { type: "Live", done: "dear", partial: "" }, { type: "Fallback", on: true });
  await expect(page.getByRole("img", { name: "Ctrl plus Shift plus D" })).toBeVisible();
});

test("an error with heard words offers to copy them", async ({ page }) => {
  await fire(page, SHOW, { type: "Live", done: "the words I said", partial: "" }, { type: "Error", message: "The writing model stopped" });
  await page.getByRole("button", { name: "Copy what was heard" }).click();
  const copied = await page.evaluate(() =>
    (window as unknown as { __clip?: string }).__clip,
  );
  expect(copied).toBe("the words I said");
});

async function fireRaw(page: Page, event: string, payload: unknown) {
  await page.evaluate(
    ([name, p]) => {
      const w = window as unknown as Record<string, unknown> & { __handlers: Record<string, number[]> };
      for (const id of w.__handlers[name as string] ?? []) {
        (w[`_${id}`] as (e: unknown) => void)({ event: name, id: 0, payload: p });
      }
    },
    [event, payload] as const,
  );
}

test("mic levels drive the waveform once the core sends them", async ({ page }) => {
  // Still drawing under reduced motion, so only a level can change the line's shape.
  await page.emulateMedia({ reducedMotion: "reduce" });
  await fire(page, SHOW);
  const wave = page.locator('.wo-line .w-line:not(.wo-echo) [data-part="wave"]');
  const flat = await wave.getAttribute("d");
  await page.waitForFunction(() => {
    const w = window as unknown as { __handlers: Record<string, number[]> };
    return (w.__handlers["mic-level"] ?? []).length > 0;
  });
  for (const level of [0.2, 0.8, { level: 0.5 }]) await fireRaw(page, "mic-level", level);
  await expect(wave).not.toHaveAttribute("d", flat!);
});

test("overlay-exit glides the stack out before the core hides the window", async ({ page }) => {
  await fire(page, SHOW, ...DRAFT);
  await page.waitForFunction(() => {
    const w = window as unknown as { __handlers: Record<string, number[]> };
    return (w.__handlers["overlay-exit"] ?? []).length > 0;
  });
  await fireRaw(page, "overlay-exit", null);
  await expect(page.getByTestId("overlay-root")).toHaveAttribute("data-exiting", "true");
  await fire(page, SHOW);
  await expect(page.getByTestId("overlay-root")).not.toHaveAttribute("data-exiting", "true");
});

// D1-FLOW (t6-be-flow 95f4b58) ships overlay_retry and overlay_open_settings: the error card's
// Try again and Open settings are live. Open settings shows only where the fix is in Settings.
test("Try again calls overlay_retry; a plain error offers no Open settings", async ({ page }) => {
  await fire(page, SHOW, { type: "Error", message: "The writing model stopped" });
  await expect(page.getByRole("alert")).toBeVisible();
  await expect(page.getByRole("button", { name: "Open settings" })).toHaveCount(0);
  await page.getByRole("button", { name: "Try again" }).click();
  await expect.poll(() => calls(page).then((c) => c.map((x) => x.cmd))).toContain("overlay_retry");
});

test("an error whose fix is in Settings offers Open settings, which calls overlay_open_settings", async ({ page }) => {
  await fire(page, SHOW, { type: "Error", message: "mic_permission" });
  await page.getByRole("button", { name: "Open settings" }).click();
  await expect.poll(() => calls(page).then((c) => c.map((x) => x.cmd))).toContain("overlay_open_settings");
});

test("a known error says the problem and the fix, not the core's text", async ({ page }) => {
  await fire(page, SHOW, { type: "Error", message: "mic_permission" });
  await expect(page.getByRole("alert")).toContainText("Tellwright can't use the microphone.");
  await expect(page.getByRole("alert")).toContainText("Privacy & security");
  await expect(page.getByRole("alert")).not.toContainText("mic_permission");
  await fire(page, { type: "Error", message: "model_missing: gemma-4-e4b-q4" });
  await expect(page.getByRole("alert")).toContainText("A model Tellwright needs isn't downloaded.");
});

test.describe("verification round 1", () => {
  const failNext = (page: Page, cmd: string, error: string) =>
    page.evaluate(([c, e]) => ((window as unknown as { __fail: Record<string, string> }).__fail[c] = e), [cmd, error]);

  test("mic-level f32 arrays drive the waveform (vf-21)", async ({ page }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await fire(page, SHOW);
    const wave = page.locator('.wo-line .w-line:not(.wo-echo) [data-part="wave"]');
    const flat = await wave.getAttribute("d");
    await page.waitForFunction(() => {
      const w = window as unknown as { __handlers: Record<string, number[]> };
      return (w.__handlers["mic-level"] ?? []).length > 0;
    });
    await fireRaw(page, "mic-level", [0.1, 0.9, 0.4, 0.7]);
    await expect(wave).not.toHaveAttribute("d", flat!);
  });

  test("Close dismisses the card even when cancel fails (vf-23)", async ({ page }) => {
    await fire(page, SHOW, ...DRAFT, { type: "Error", message: "model_failed: exit 3" });
    await failNext(page, "cancel", "not built");
    await page.getByRole("button", { name: "Close" }).click();
    await expect(page.getByRole("alert")).toHaveCount(0);
    await expect(page.getByTestId("overlay-draft")).toBeVisible();
  });

  test("a late Error after Hide stays hidden (vf-24)", async ({ page }) => {
    await fire(page, SHOW, { type: "Hide" }, { type: "Error", message: "model_failed: late" });
    await expect(page.getByRole("alert")).toHaveCount(0);
    await expect(page.getByTestId("overlay-root")).toHaveAttribute("data-view", "hidden");
  });

  test("Esc in the comment field ends commenting and keeps the draft (vf-25)", async ({ page }) => {
    await fire(page, SHOW, ...DRAFT, { type: "Commenting", on: true });
    await page.getByRole("textbox", { name: "What should change?" }).press("Escape");
    await expect(page.getByRole("textbox", { name: "What should change?" })).toHaveCount(0);
    await expect(page.getByTestId("overlay-draft")).toBeVisible();
    expect((await calls(page)).map((c) => c.cmd)).not.toContain("cancel");
  });

  test("Close stays clickable after a local error swaps the buttons (vf-22)", async ({ page }) => {
    await fire(page, SHOW, ...DRAFT);
    await failNext(page, "accept_draft", "not built");
    await page.getByRole("button", { name: "Accept" }).click();
    await expect(page.getByRole("alert")).toBeVisible();
    // Read once nothing is gliding, so the box and the rects are of the same layout (t6-vf-142).
    await settledRects(page);
    const close = await page.getByRole("button", { name: "Close" }).boundingBox();
    const dpr = await page.evaluate(() => window.devicePixelRatio);
    await expect
      .poll(async () => {
        const rects = (await page.evaluate(() => {
          const w = window as unknown as { __emitted: { event: string; payload: { rects: { x: number; y: number; width: number; height: number }[] } }[] };
          const all = w.__emitted.filter((e) => e.event === "overlay-rects");
          return all[all.length - 1]?.payload.rects ?? [];
        })) as { x: number; y: number; width: number; height: number }[];
        const cx = (close!.x + close!.width / 2) * dpr;
        const cy = (close!.y + close!.height / 2) * dpr;
        return rects.some((r) => cx >= r.x && cx <= r.x + r.width && cy >= r.y && cy <= r.y + r.height);
      })
      .toBe(true);
  });
});

test.describe("verification round 2", () => {
  const failNext = (page: Page, cmd: string, error: string) =>
    page.evaluate(([c, e]) => ((window as unknown as { __fail: Record<string, string> }).__fail[c] = e), [cmd, error]);

  test("a dismissed error doesn't hide the same error next time (vf-27)", async ({ page }) => {
    await fire(page, SHOW, { type: "Error", message: "mic_missing: no device" });
    await page.getByRole("button", { name: "Close" }).click();
    await expect(page.getByRole("alert")).toHaveCount(0);
    await fire(page, { type: "Hide" }, SHOW, { type: "Error", message: "mic_missing: no device" });
    await expect(page.getByRole("alert")).toContainText("No microphone found.");
  });

  test("Esc in the comment field tells the core commenting ended (vf-28)", async ({ page }) => {
    await fire(page, SHOW, ...DRAFT, { type: "Commenting", on: true });
    await page.getByRole("textbox", { name: "What should change?" }).press("Escape");
    expect((await calls(page)).map((c) => c.cmd)).toContain("end_comment");
  });

  test("Esc on the error card dismisses it even when cancel fails (vf-31)", async ({ page }) => {
    await fire(page, SHOW, { type: "Error", message: "model_failed: exit 3" });
    await failNext(page, "cancel", "not built");
    await page.keyboard.press("Escape");
    await expect(page.getByRole("alert")).toHaveCount(0);
  });
});

test.describe("meaning check (planner #29/#30)", () => {
  const CHECKED = (missing: unknown[]) => [
    { type: "DraftChunk", text: "Let's meet on Friday." },
    { type: "DraftDone", missing },
  ];

  test("a flagged draft shows as usual with a quiet chip; Enter still accepts", async ({ page }) => {
    await fire(page, SHOW, ...CHECKED([{ kind: "Negation", text: "not" }, { kind: "Number", text: "June 6" }]));
    await expect(page.getByTestId("overlay-draft")).toHaveText("Let's meet on Friday.");
    await expect(page.getByTestId("overlay-missing")).toHaveText("May have dropped: not, June 6");
    await page.keyboard.press("Enter");
    expect((await calls(page)).map((c) => c.cmd)).toEqual(["accept_draft"]);
  });

  test("Use my words instead calls use_my_words", async ({ page }) => {
    await fire(page, SHOW, ...CHECKED([{ kind: "Name", text: "Priya" }]));
    await page.getByRole("button", { name: "Use my words instead" }).click();
    expect((await calls(page)).map((c) => c.cmd)).toEqual(["use_my_words"]);
  });

  test("nothing flagged: no note and no action (ruling, planner #30)", async ({ page }) => {
    await fire(page, SHOW, ...CHECKED([]));
    await expect(page.getByTestId("overlay-missing")).toHaveCount(0);
    await expect(page.getByRole("button", { name: "Use my words instead" })).toHaveCount(0);
  });

  test("a flagged draft reports the action as clickable too", async ({ page }) => {
    await fire(page, SHOW, ...CHECKED([{ kind: "Number", text: "June 6" }]));
    // The draft box (t10 W5), Discard, Use my words instead, Comment, Accept.
    await expect.poll(() => lastRects(page).then((r) => r?.length)).toBe(5);
  });

  test("an absent missing (older core) is empty: no note and no action", async ({ page }) => {
    await fire(page, SHOW, ...DRAFT);
    await expect(page.getByTestId("overlay-missing")).toHaveCount(0);
    await expect(page.getByRole("button", { name: "Use my words instead" })).toHaveCount(0);
  });
});

test("a long missing list names three and counts the rest (vf-36)", async ({ page }) => {
  const many = ["not", "June 6", "Priya", "12", "never"].map((text) => ({ kind: "Number", text }));
  await fire(page, SHOW, { type: "DraftChunk", text: "Draft." }, { type: "DraftDone", missing: many });
  await expect(page.getByTestId("overlay-missing")).toHaveText("May have dropped: not, June 6, Priya and 2 more");
  await expect(page.getByRole("button", { name: "Accept" })).toBeInViewport();
});

test.describe("verification round 4", () => {
  const rectEmits = (page: Page) =>
    page.evaluate(() => {
      const w = window as unknown as { __emitted: { event: string }[] };
      return w.__emitted.filter((e) => e.event === "overlay-rects").length;
    });

  test("rects are sent again when the core shows the window, even if nothing moved (vf-80)", async ({ page }) => {
    await fire(page, SHOW, ...DRAFT);
    await expect.poll(() => lastRects(page).then((r) => r?.length)).toBe(4); // the draft box (t10 W5) and three buttons
    // Settled first and counted exactly, so a glide still ending can't stand in for the re-send, nor
    // an in-between render of Show + draft (t6-vf-141).
    await settledRects(page);
    const before = await rectEmits(page);
    // The core clears the overlay's rects on every show; the page becomes visible again.
    await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
    await expect.poll(() => rectEmits(page)).toBe(before + 1);
    // A Show from the core (a new session, same layout) also re-sends them.
    await fire(page, SHOW, ...DRAFT);
    await expect.poll(() => rectEmits(page)).toBe(before + 2);
    await settledRects(page);
    expect(await rectEmits(page)).toBe(before + 2);
  });

  test("voice-line transitions don't re-measure the buttons (vf-83)", async ({ page }) => {
    // Commenting shows both the mic wave and buttons to measure.
    await fire(page, SHOW, ...DRAFT, { type: "Commenting", on: true });
    await expect(page.locator(".wo-line svg").first()).toBeAttached();
    // Starting a comment swaps the draft box (t10 W5) for its text; let that layout's own
    // measuring finish before counting, so only the transitions below are counted.
    await settledRects(page);
    await page.evaluate(() => {
      const w = window as unknown as { __measures: number };
      w.__measures = 0;
      const orig = Element.prototype.getBoundingClientRect;
      Element.prototype.getBoundingClientRect = function (this: Element) {
        w.__measures++;
        return orig.call(this);
      };
    });
    const measures = () => page.evaluate(() => (window as unknown as { __measures: number }).__measures);
    await page.locator(".wo-line svg").first().dispatchEvent("transitionend", { bubbles: true });
    expect(await measures()).toBe(0);
    await page.getByTestId("overlay-root").dispatchEvent("transitionend", { bubbles: true });
    await expect.poll(measures).toBeGreaterThan(0);
  });
});

test("a Show with identical content re-sends identical rects (vf-84)", async ({ page }) => {
  await fire(page, SHOW, ...DRAFT);
  await expect.poll(() => lastRects(page).then((r) => r?.length)).toBe(4); // the draft box (t10 W5) and three buttons
  const first = await settledRects(page);
  const emits = () =>
    page.evaluate(
      () => (window as unknown as { __emitted: { event: string }[] }).__emitted.filter((e) => e.event === "overlay-rects").length,
    );
  const before = await emits();
  await fire(page, SHOW, ...DRAFT);
  await expect.poll(emits).toBeGreaterThan(before);
  expect(await settledRects(page)).toEqual(first);
  // One send: Show + draft render once, with no in-between layout sent (t6-vf-141).
  expect(await emits()).toBe(before + 1);
});

test("DraftReplace swaps in the final draft before Accept enables; Accept inserts what shows", async ({ page }) => {
  await fire(page, SHOW, { type: "DraftChunk", text: "Hey Alex, " }, { type: "DraftChunk", text: "can we mee" });
  await fire(page, { type: "DraftReplace", text: "Dear Alex, could we meet on Friday?" });
  await expect(page.getByTestId("overlay-draft")).toHaveText("Dear Alex, could we meet on Friday?");
  await expect(page.getByRole("button", { name: "Accept" })).toBeDisabled();
  await fire(page, { type: "DraftDone" });
  await expect(page.getByTestId("overlay-draft")).toHaveText("Dear Alex, could we meet on Friday?");
  await page.getByRole("button", { name: "Accept" }).click();
  expect((await calls(page)).map((c) => c.cmd)).toEqual(["accept_draft"]);
});

test("Inserted via clipboard shows a calm Ctrl+V note and nothing clickable", async ({ page }) => {
  // t6-vf-92: let the draft draw first (its box and three buttons), or the empty rects below prove nothing.
  await fire(page, SHOW, ...DRAFT);
  await expect.poll(() => lastRects(page).then((r) => r?.length)).toBe(4);
  await fire(page, { type: "Inserted", via: "clipboard" });
  await expect(page.getByTestId("overlay-copied")).toHaveText("Copied. Press Ctrl+V to paste.");
  await expect(page.getByRole("button")).toHaveCount(0);
  await expect.poll(() => lastRects(page)).toEqual([]);
});

test("Inserted via paste shows no note", async ({ page }) => {
  await fire(page, SHOW, ...DRAFT, { type: "Inserted", via: "pasted" });
  await expect(page.getByTestId("overlay-copied")).toHaveCount(0);
});

test("the copied note drops the target ring (the text went to the clipboard, not the box)", async ({ page }) => {
  await fire(page, SHOW, ...DRAFT, { type: "Inserted", via: "clipboard" });
  await expect(page.locator(".w-target-ring")).toHaveCount(0);
});

// planner #36, Task 4: overlay_shows_partly_typed_note.
test("overlay_shows_partly_typed_note: only part went in, the note says what is on the clipboard", async ({ page }) => {
  await fire(page, SHOW, ...DRAFT);
  await expect.poll(() => lastRects(page).then((r) => r?.length)).toBe(4); // t6-vf-92: the draft's rects exist before they are cleared
  await fire(page, { type: "Inserted", via: "partly_typed" });
  const note = page.getByTestId("overlay-partly-typed");
  await expect(note).toContainText("Only part went in");
  await expect(note).toContainText("The full text is copied. Delete the typed part before you paste.");
  await expect(page.locator(".wo-ring")).toHaveCount(0);
  await expect(page.getByRole("button")).toHaveCount(0);
  await expect(page.getByRole("status")).toHaveText("Only part went in. The full text is copied. Delete the typed part before you paste.");
  await expect.poll(() => lastRects(page)).toEqual([]);
});

test("Inserted via clipboard still shows the copied pill, not the partly-typed note", async ({ page }) => {
  await fire(page, SHOW, ...DRAFT, { type: "Inserted", via: "clipboard" });
  await expect(page.getByTestId("overlay-copied")).toBeVisible();
  await expect(page.getByTestId("overlay-partly-typed")).toHaveCount(0);
});

test("the partly-typed hint sits beside the lead, not pushed to the far edge (t6-vf-132)", async ({ page }) => {
  await fire(page, SHOW, ...DRAFT, { type: "Inserted", via: "partly_typed" });
  // Measure once it has stopped moving: three reads of a growing pill don't compare.
  await page.locator(".wo-partly-lead").waitFor();
  await page.evaluate(() =>
    Promise.all(
      document
        .getAnimations()
        .filter((a) => a.effect?.getTiming().iterations !== Infinity)
        .map((a) => a.finished.catch(() => {})),
    ),
  );
  const lead = await page.locator(".wo-partly-lead").boundingBox();
  const hint = await page.locator(".wo-partly-hint").boundingBox();
  const dot = await page.locator(".wo-partly-dot").boundingBox();
  expect(lead && hint && dot).toBeTruthy();
  // Same line: the hint starts one gap after the lead. Wrapped: it starts at the row's left edge,
  // where the dot is (t6-vf-139).
  const sameLine = Math.abs(hint!.y - lead!.y) < 4;
  if (sameLine) expect(hint!.x - (lead!.x + lead!.width)).toBeLessThanOrEqual(12);
  else expect(Math.abs(hint!.x - dot!.x)).toBeLessThanOrEqual(2);
});

for (const via of ["partly_typed", "clipboard"]) {
  test(`an Error after the ${via} note replaces it at once; latest event wins (t6-vf-135)`, async ({ page }) => {
    await fire(page, SHOW, ...DRAFT, { type: "Inserted", via }, { type: "Error", message: "mic_missing" });
    await expect(page.getByRole("alert")).toBeVisible();
    await expect(page.getByTestId("overlay-partly-typed")).toHaveCount(0);
    await expect(page.getByTestId("overlay-copied")).toHaveCount(0);
  });
}

// r3-F1 (CoS ruling, Dict Backend b15a04f): Windows refused the overlay the foreground, so the card
// asks for a click instead of Whisper forcing focus.
test.describe("NeedsClick", () => {
  // The headless page has focus; the real overlay window doesn't when the core sends NeedsClick
  // (a focused window ignores it, t6-vf-176).
  test.beforeEach(async ({ page }) => {
    await page.evaluate(() => {
      document.hasFocus = () => false;
    });
  });

  test("asks for a click in the clickable area; the click clears it and Enter then accepts", async ({ page }) => {
    // t6-vf-175: the Enter hook died while loading, so the prompt holds while the draft streams in.
    await fire(page, SHOW, { type: "Loading" }, { type: "NeedsClick" }, ...DRAFT);
    const prompt = page.getByTestId("overlay-needs-click");
    await expect(prompt).toHaveText("Click here to continue");
    await expect(page.getByRole("status")).toHaveText("Click here to continue. Draft ready. Press Enter to insert it.");
    // The prompt is one of the rects the core makes clickable, or the click falls through to the app.
    const rects = (await settledRects(page)) as { x: number; y: number; width: number; height: number }[];
    const box = (await prompt.boundingBox())!;
    expect(rects).toContainEqual({
      x: Math.round(box.x),
      y: Math.round(box.y),
      width: Math.round(box.width),
      height: Math.round(box.height),
    });
    await prompt.click();
    await expect(prompt).toHaveCount(0);
    await page.keyboard.press("Enter");
    await expect.poll(() => calls(page).then((c) => c.map((x) => x.cmd))).toContain("accept_draft");
  });

  test("after Commenting on, the click leaves focus in the comment box", async ({ page }) => {
    await fire(page, SHOW, ...DRAFT, { type: "Commenting", on: true }, { type: "NeedsClick" });
    const box = page.getByRole("textbox", { name: "What should change?" });
    await page.getByTestId("overlay-needs-click").click();
    await expect(page.getByTestId("overlay-needs-click")).toHaveCount(0);
    await expect(box).toBeFocused();
    await page.keyboard.type("shorter");
    await expect(box).toHaveValue("shorter");
  });

  test("a window that already has focus shows no prompt (t6-vf-176)", async ({ page }) => {
    await page.evaluate(() => {
      document.hasFocus = () => true;
    });
    await fire(page, SHOW, ...DRAFT, { type: "NeedsClick" });
    await expect(page.getByTestId("overlay-draft")).toBeVisible();
    await expect(page.getByTestId("overlay-needs-click")).toHaveCount(0);
  });
});

// t10 W5: the finished draft is fixed by typing, and the words a fix taught are offered back.
// Captures for the Design Lead (light and dark); the draft box is part of the clickable area.
for (const scheme of ["light", "dark"] as const) {
  test(`t10 W5: draft fix and learned notice, ${scheme}`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme });
    await fire(
      page,
      { type: "Show", placement: "centered" },
      { type: "Mode", label: "Email" },
      { type: "DraftChunk", text: "Hi Orivan, the Tori build is green and ready for review." },
      { type: "DraftDone", missing: [] },
    );
    const box = page.getByRole("textbox", { name: "Draft. Type to fix it; Enter inserts it." });
    await box.click();
    await box.fill("Hi Oriven, the Tauri build is green and ready for review.");
    await page.screenshot({ path: `test-results/w5-draft-${scheme}.png` });
    await box.press("Enter");
    await expect
      .poll(async () => (await calls(page)).filter((c) => c.cmd === "accept_draft_edited").map((c) => c.args))
      .toEqual([{ text: "Hi Oriven, the Tauri build is green and ready for review." }]);

    await fire(
      page,
      { type: "Inserted", via: "pasted" },
      { type: "Learned", id: 1, text: "Oriven", heard: "Orivan", active: false, ask_after_paste: true },
      { type: "Learned", id: 2, text: "Tauri", heard: "Tori", active: true, ask_after_paste: false },
    );
    await expect(page.getByTestId("overlay-learned")).toContainText("Learned “Oriven”");
    await page.screenshot({ path: `test-results/w5-learned-${scheme}.png` });
  });
}

test.describe("t6-31 (decision 70): the overlay's agent mode", () => {
  test("listening reads as the agent, with how to send and cancel", async ({ page }) => {
    await fire(page, { type: "AgentStart" });
    const card = page.getByTestId("overlay-agent");
    await expect(card).toContainText("Agent · listening");
    await expect(card).toContainText("Say what you need done…");
    await fire(page, { type: "AgentText", text: "make flashcards from my recipe notes" });
    await expect(card).toContainText("make flashcards from my recipe notes");
    const pill = page.locator(".wo-pill");
    await expect(pill).toContainText("Enter");
    await expect(pill).not.toContainText("CtrlAltA"); // Enter alone while the key hook is on
    await fire(page, { type: "Fallback", on: true });
    await expect(pill).toContainText("CtrlAltA"); // keycaps: Ctrl, Alt, A
    await fire(page, { type: "Fallback", on: false });
    // Design pass P3: "Send" and "Cancel", worded as every other pill words its keys.
    await expect(pill).toContainText("Send");
    await expect(pill).toContainText("Esc");
    await expect(pill).toContainText("Cancel");
  });

  test("sent says so, briefly", async ({ page }) => {
    await fire(page, { type: "AgentStart" }, { type: "AgentText", text: "quiz me tomorrow" }, { type: "AgentSent" });
    await expect(page.locator(".wo-pill")).toHaveText("Sent to agent");
    await expect(page.getByTestId("overlay-agent")).toHaveCount(0);
  });

  test("Stop all on the overlay goes through the session: one call stops every job and ends the take", async ({ page }) => {
    await fire(page, { type: "AgentStart" }, { type: "AgentText", text: "never mind" });
    const stop = page.getByRole("button", { name: "Stop all" });
    await expect(stop).toBeVisible();
    await expect(stop).toHaveAttribute("data-interactive"); // in the clickable rects
    await expect(stop).toContainText("ShiftEsc");
    await stop.click();
    // Dict Backend's agent_overlay_stop_all stops all, cancels the take (never sends) and says AgentStopped.
    await expect.poll(async () => (await calls(page)).map((c) => c.cmd)).toEqual(["agent_overlay_stop_all"]);
  });

  test("Shift+Esc stops all; a plain Esc only cancels the take", async ({ page }) => {
    await fire(page, { type: "AgentStart" });
    await page.keyboard.press("Shift+Escape");
    await expect.poll(async () => (await calls(page)).map((c) => c.cmd)).toEqual(["agent_overlay_stop_all"]);
    await fire(page, { type: "AgentStart" });
    await page.keyboard.press("Escape");
    await expect.poll(async () => (await calls(page)).map((c) => c.cmd)).toEqual(["agent_overlay_stop_all", "cancel"]);
  });

  test("AgentStopped says how many it stopped", async ({ page }) => {
    await fire(page, { type: "AgentStart" }, { type: "AgentStopped", stopped: 2 });
    await expect(page.locator(".wo-pill")).toHaveText("Stopped: 2 jobs and requests ended.");
    await expect(page.getByTestId("overlay-agent")).toHaveCount(0);
    await fire(page, { type: "AgentStart" }, { type: "AgentStopped", stopped: 0 });
    await expect(page.locator(".wo-pill")).toHaveText("Nothing was running.");
  });

  test("with work mode off, the agent key's prompt names the agent", async ({ page }) => {
    await fire(page, { type: "WorkPrompt", feature: "agent" });
    await expect(page.locator(".wo-text")).toHaveText("Turn on work mode to talk to the agent?");
  });

  test("Shift+Esc outside agent mode is just Esc", async ({ page }) => {
    await fire(page, SHOW);
    await page.keyboard.press("Shift+Escape");
    // d192: a take's Esc is the core's (overlay_esc), never a stop-all outside agent mode.
    await expect.poll(async () => (await calls(page)).map((c) => c.cmd)).toEqual(["overlay_esc"]);
  });
});

// A window can stop drawing frames (or be late with its first), and every entrance starts
// transparent: the card must not depend on a motion having run.
const NO_FRAMES: [string, Ev[]][] = [
  ["listening", [SHOW, { type: "Live", done: "dear alex", partial: "could we" }]],
  ["loading", [SHOW, { type: "Live", done: "hello", partial: "" }, { type: "Loading" }]],
  ["the context question", [SHOW, { type: "Live", done: "hi", partial: "" }, { type: "ContextStart" }, { type: "Context", text: "this note is for my landlord" }]],
  ["the draft", [SHOW, ...DRAFT]],
  ["the comment box", [SHOW, ...DRAFT, { type: "Commenting", on: true }, { type: "CommentText", text: "shorter" }]],
  ["the work-mode card", [{ type: "WorkPrompt", feature: "dictation" }]],
  ["the agent", [{ type: "AgentStart" }, { type: "AgentText", text: "start a ten minute timer" }]],
  ["an error", [SHOW, { type: "Error", message: "Microphone not found" }]],
  ["copied", [SHOW, ...DRAFT, { type: "Inserted", via: "clipboard" }]],
  ["partly typed", [SHOW, ...DRAFT, { type: "Inserted", via: "partly_typed" }]],
  ["a learned word", [SHOW, ...DRAFT, { type: "Learned", id: 7, text: "Oriven", heard: "Orivan", active: false, ask_after_paste: false }]],
  ["a call", [{ type: "CallPrompt", app: { id: "zoom", display: "Zoom" } }]],
];

/** Where everything in the overlay is and how opaque, leaving out what moves for ever. */
const drawn = (page: Page, skip: string[]) =>
  page.evaluate((skipped) => {
    const out: string[] = [];
    for (const el of document.querySelectorAll<HTMLElement>(".wo-root *")) {
      if (el.closest(skipped.join(",")) || el.closest("svg, canvas")) continue;
      const r = el.getBoundingClientRect();
      let seen = 1;
      for (let n: Element | null = el; n; n = n.parentElement) seen *= Number(getComputedStyle(n).opacity);
      out.push(`${el.tagName}.${el.getAttribute("class")} ${[r.x, r.y, r.width, r.height].map(Math.round).join(",")} ${seen.toFixed(2)}`);
    }
    return out;
  }, skip);

for (const [name, events] of NO_FRAMES) {
  test(`with no frames, ${name} still reaches its final state`, async ({ page }) => {
    await fire(page, ...events);
    await page.waitForTimeout(400);
    // Not the call card's countdown: it runs until the card goes.
    await page.waitForFunction(() =>
      document.getAnimations().every((a) => {
        const el = (a.effect as KeyframeEffect | null)?.target;
        return el?.matches(".wo-call-hairline") || a.effect?.getTiming().iterations === Infinity || a.playState !== "running";
      }),
    );
    await page.waitForTimeout(300);
    // What never stops moving can't be compared: the wave, the nib, a countdown, anything looping.
    const skip = await page.evaluate(() => [
      ".w-wave",
      ".wo-nib",
      ".wo-call-hairline",
      ...document.getAnimations().flatMap((a) => {
        const el = (a.effect as KeyframeEffect | null)?.target;
        return el && a.effect?.getTiming().iterations === Infinity && el.classList.length ? [`.${el.classList[0]}`] : [];
      }),
    ]);
    const moved = { drawn: await drawn(page, skip), rects: await lastRects(page) };

    await page.reload();
    await expect.poll(() => page.evaluate(() => (window as unknown as { __ready: unknown[] }).__ready.length)).toBeGreaterThan(0);
    const cdp = await page.context().newCDPSession(page);
    await cdp.send("Animation.enable");
    await cdp.send("Animation.setPlaybackRate", { playbackRate: 0 });
    await page.evaluate(() => {
      window.requestAnimationFrame = () => 0;
    });
    await fire(page, ...events);
    await page.waitForTimeout(700);
    expect(await drawn(page, skip)).toEqual(moved.drawn);
    expect(await lastRects(page)).toEqual(moved.rects);
  });
}

// A card change can land while the last one's frame check is still waiting. The clock and the frames
// are the test's own here, so the order is exact.
type Held = { __frames: FrameRequestCallback[] };

async function holdFrames(page: Page) {
  await page.clock.install();
  await page.reload();
  await expect.poll(() => page.evaluate(() => (window as unknown as { __ready: unknown[] }).__ready.length)).toBeGreaterThan(0);
  await expect
    .poll(() => page.evaluate(() => (window as unknown as { __handlers: Record<string, number[]> }).__handlers["overlay-exit"]?.length ?? 0))
    .toBeGreaterThan(0);
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Animation.enable");
  await cdp.send("Animation.setPlaybackRate", { playbackRate: 0 });
  await page.clock.pauseAt(Date.now() + 60_000);
  await page.evaluate(() => {
    const w = window as unknown as Held;
    w.__frames = [];
    window.requestAnimationFrame = (f) => w.__frames.push(f);
  });
}
const framesAsked = (page: Page) => page.evaluate(() => (window as unknown as Held).__frames.length);
/** How many frames are asked for by now: more than the check's own, the card asks for some too. */
async function askedSoFar(page: Page) {
  await expect.poll(() => framesAsked(page)).toBeGreaterThan(0);
  return framesAsked(page);
}
/** A message posted now is handled after React's own, so the change's effects have run. */
const effectsRun = (page: Page) =>
  page.evaluate(
    () =>
      new Promise<void>((done) => {
        const channel = new MessageChannel();
        channel.port1.onmessage = () => done();
        channel.port2.postMessage(null);
      }),
  );
/** One frame: what was asked for by then runs; what is asked for later never does. */
const drawOneFrame = (page: Page, asked: number) =>
  page.evaluate((n) => (window as unknown as Held).__frames.splice(0, n).forEach((f) => f(performance.now())), asked);
const stackOpacity = (page: Page) => page.locator(".wo-stack").evaluate((el) => Number(getComputedStyle(el).opacity));

test("a change during a waiting frame check is checked too: with no more frames the card ends visible", async ({ page }) => {
  await holdFrames(page);
  await fire(page, SHOW);
  const asked = await askedSoFar(page);
  await fire(page, { type: "Error", message: "Microphone not found" });
  await expect(page.getByText("Microphone not found")).toBeAttached();
  await drawOneFrame(page, asked);
  await page.clock.runFor(700);
  await expect.poll(() => stackOpacity(page)).toBe(1);
});

test("an exit during a waiting frame check is checked too: with no more frames the card ends hidden", async ({ page }) => {
  await holdFrames(page);
  await fire(page, SHOW, ...DRAFT);
  const asked = await askedSoFar(page);
  await fireRaw(page, "overlay-exit", null);
  await expect(page.getByTestId("overlay-root")).toHaveAttribute("data-exiting", "true");
  await drawOneFrame(page, asked);
  await page.clock.runFor(700);
  await expect.poll(() => stackOpacity(page)).toBe(0);
});

test("changes that keep coming don't put a waiting frame check off", async ({ page }) => {
  await holdFrames(page);
  await fire(page, SHOW);
  await effectsRun(page);
  await drawOneFrame(page, await askedSoFar(page));
  const root = page.getByTestId("overlay-root");
  await expect(root).not.toHaveAttribute("data-still");
  // No frame from here on, and a change every 100 ms, each one before the last one's wait is over.
  for (const message of ["first fault", "second fault", "third fault"]) {
    await page.clock.runFor(100);
    await fire(page, { type: "Error", message });
    await expect(page.getByText(message)).toBeAttached();
    await effectsRun(page);
  }
  // 200 ms after the first of the three, none since the last.
  await expect(root).toHaveAttribute("data-still", "true");
});
