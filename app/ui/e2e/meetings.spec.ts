import { expect, test } from "@playwright/test";
import { baseState, calls, mockIpc, openMeeting, openMeetings, type MockState } from "./support/meetingsMock";

// The Meetings tab and the notepad: Tauri's IPC is mocked by ./support/meetingsMock.

test.describe("Meetings tab", () => {
  test("lists meetings newest first, and a row opens its page", async ({ page }) => {
    await mockIpc(page, baseState());
    await openMeetings(page);
    const list = page.getByRole("navigation", { name: "Your meetings" });
    await expect(list.getByRole("button")).toHaveText([/Budget review/, /Untitled meeting/, /Monday sync/]);
    await list.getByRole("button").first().click();
    await expect(page.getByRole("heading", { level: 1, name: "Budget review" })).toBeVisible();
    await page.getByRole("button", { name: "Back to meetings" }).click();
    await expect(list.getByRole("button").first()).toBeFocused();
  });

  test("shows the summary, then the named transcript with the flagged moment marked", async ({ page }) => {
    await mockIpc(page, baseState());
    await openMeeting(page);
    await expect(page.getByRole("tabpanel")).toContainText("The budget is fine.");
    await page.getByRole("tab", { name: "Transcript" }).click();
    const panel = page.getByRole("tabpanel");
    await expect(panel).toContainText("Welcome everyone.");
    // The speakers are listed above the transcript too, so this looks at the lines themselves.
    await expect(panel.locator("ol").getByRole("button", { name: "Rename Ada Lovelace" })).toBeVisible();
    // The flag at 0:45 marks 0:15 to 0:45 as important: the 0:40 line.
    await expect(panel.locator("li[data-flagged]")).toHaveCount(1);
    await expect(panel.locator("li[data-flagged]")).toContainText("the budget is fine");
    await page.getByRole("tab", { name: "Your notes" }).click();
    await expect(page.getByRole("tabpanel")).toContainText("2. hiring");
  });

  test("renaming a speaker calls meeting_speaker_rename and shows the new name", async ({ page }) => {
    await mockIpc(page, baseState());
    await openMeeting(page);
    await page.getByRole("tab", { name: "Transcript" }).click();
    await page.getByRole("tabpanel").locator("ol").getByRole("button", { name: "Rename Speaker 2" }).click();
    const input = page.getByRole("textbox", { name: "New name" });
    await input.fill("Grace Hopper");
    await input.press("Enter");
    expect(await calls(page, "meeting_speaker_rename")).toEqual([{ meeting: 3, label: "S2", name: "Grace Hopper" }]);
    await expect(page.getByText("Tellwright will know Grace Hopper's voice next time.")).toBeVisible();
    await expect(page.getByRole("button", { name: "Rename Grace Hopper" }).first()).toBeVisible();
  });

  test("Esc cancels a rename without calling the core", async ({ page }) => {
    await mockIpc(page, baseState());
    await openMeeting(page);
    await page.getByRole("tab", { name: "Transcript" }).click();
    await page.getByRole("region", { name: "People" }).getByRole("button", { name: "Rename Ada Lovelace" }).click();
    const input = page.getByRole("textbox", { name: "New name" });
    await input.fill("Nobody");
    await input.press("Escape");
    expect(await calls(page, "meeting_speaker_rename")).toEqual([]);
  });

  test("start calls meeting_start, and the button becomes Stop, which calls meeting_stop", async ({ page }) => {
    await mockIpc(page, baseState());
    await openMeetings(page);
    await page.getByRole("button", { name: "Start meeting notes" }).click();
    expect(await calls(page, "meeting_start")).toHaveLength(1);
    const back = page.getByRole("button", { name: "Back to meetings" });
    await back.click();
    await expect(page.getByRole("navigation", { name: "Your meetings" })).toContainText("Recording");
    await page.getByRole("button", { name: "Stop", exact: true }).click();
    expect(await calls(page, "meeting_stop")).toHaveLength(1);
    await back.click();
    await expect(page.getByRole("button", { name: "Start meeting notes" })).toBeVisible();
  });

  test("an empty list explains what meeting notes do", async ({ page }) => {
    await mockIpc(page, { meetings: [], details: {} });
    await openMeetings(page);
    await expect(page.getByRole("heading", { name: "No meetings yet" })).toBeVisible();
  });

  test("a failed summary offers Try again, which calls meeting_summary_retry", async ({ page }) => {
    const state = baseState();
    (state.meetings.find((m: any) => m.id === 3) as any).status = "failed";
    state.details[3].summary = "";
    await mockIpc(page, state);
    await openMeeting(page);
    await expect(page.getByText("The summary couldn't be written.")).toBeVisible();
    await page.getByRole("button", { name: "Try again" }).click();
    expect(await calls(page, "meeting_summary_retry")).toEqual([{ id: 3 }]);
  });

  test("notes can be edited after the call (meeting_notes_set, debounced)", async ({ page }) => {
    await mockIpc(page, baseState());
    await openMeeting(page);
    await page.getByRole("tab", { name: "Your notes" }).click();
    const notes = page.getByRole("textbox", { name: "Your notes" });
    await expect(notes).toHaveValue("1. budget\n2. hiring");
    await notes.press("Control+End");
    await notes.pressSequentially("\n3. launch", { delay: 10 });
    await expect
      .poll(() => calls(page, "meeting_notes_set"), { timeout: 3000 })
      .toEqual([{ id: 3, text: "1. budget\n2. hiring\n3. launch" }]);
    // The save is announced (a live region), not just shown (t7-vf-21).
    await expect(page.getByRole("status").filter({ hasText: "Saved" })).toBeVisible();
  });

  test("settings that fail to load say so (no raw error) and load on Try again", async ({ page }) => {
    await mockIpc(page, baseState());
    await page.addInitScript(() => {
      const w = window as any;
      w.__failPrefs = true;
      const invoke = w.__TAURI_INTERNALS__.invoke;
      w.__TAURI_INTERNALS__.invoke = async (cmd: string, args: unknown) => {
        if (cmd === "meeting_user_name_get" && w.__failPrefs) throw "sqlite: disk I/O error";
        return invoke(cmd, args);
      };
    });
    await openMeetings(page);
    await page.getByTestId("page").getByRole("button", { name: "Settings" }).click();
    await expect(page.getByText("Couldn't load meeting settings. Try again.")).toBeVisible();
    await expect(page.getByText("sqlite")).toHaveCount(0);
    await page.evaluate(() => ((window as any).__failPrefs = false));
    await page.getByRole("button", { name: "Try again" }).click();
    await expect(page.getByRole("textbox", { name: "Your name" })).toHaveValue("Sam");
  });

  test("a meeting that fails to open offers Try again", async ({ page }) => {
    await mockIpc(page, baseState());
    await page.addInitScript(() => {
      const w = window as any;
      w.__failGet = true;
      const invoke = w.__TAURI_INTERNALS__.invoke;
      w.__TAURI_INTERNALS__.invoke = async (cmd: string, args: unknown) => {
        if (cmd === "meeting_get" && w.__failGet) throw "no such row";
        return invoke(cmd, args);
      };
    });
    await openMeeting(page);
    await expect(page.getByText("Couldn't open this meeting. Try again.")).toBeVisible();
    await expect(page.getByText("no such row")).toHaveCount(0);
    await page.evaluate(() => ((window as any).__failGet = false));
    await page.getByRole("button", { name: "Try again" }).click();
    await expect(page.getByRole("heading", { level: 1, name: "Budget review" })).toBeVisible();
  });

  test("a meeting waiting for work mode or its turn says so", async ({ page }) => {
    const state = baseState();
    (state.meetings.find((m: any) => m.id === 3) as any).status = "waiting";
    state.details[3].summary = "";
    await mockIpc(page, state);
    await openMeetings(page);
    await expect(page.getByRole("navigation", { name: "Your meetings" })).toContainText("Summary waiting");
    await page.getByRole("navigation", { name: "Your meetings" }).getByRole("button").first().click();
    await expect(page.getByText("The summary is waiting.", { exact: false })).toBeVisible();
  });

  test("t7-vf-10: notes can't be edited while the summary is being written", async ({ page }) => {
    const state = baseState();
    (state.meetings.find((m: any) => m.id === 3) as any).status = "processing";
    await mockIpc(page, state);
    await openMeeting(page);
    await page.getByRole("tab", { name: "Your notes" }).click();
    await expect(page.getByRole("tabpanel")).toContainText("2. hiring");
    await expect(page.getByRole("textbox", { name: "Your notes" })).toHaveCount(0);
  });

  test("an interrupted meeting shows the crash banner", async ({ page }) => {
    const state = baseState();
    state.meetings.push({ id: 4, started_at: "2026-11-29T11:00:00Z", ended_at: null, platform: "meet", title: "Cut off", status: "unfinished" });
    await mockIpc(page, state);
    await openMeetings(page);
    await expect(page.getByText("Tellwright closed during a meeting.")).toBeVisible();
  });

  test("settings pair the extension only when asked, and save your name", async ({ page }) => {
    await mockIpc(page, baseState());
    await openMeetings(page);
    await page.getByTestId("page").getByRole("button", { name: "Settings" }).click();
    const pair = page.getByRole("switch", { name: "Browser extension" });
    await expect(pair).not.toBeChecked();
    await expect(page.getByText("Pairing code")).toHaveCount(0);
    await pair.click();
    await expect(page.getByLabel("Pairing code", { exact: true })).toHaveText("pair-7f3a");
    await expect(page.getByLabel("Port", { exact: true })).toHaveText("47821");
    expect(await calls(page, "meeting_extension_set")).toEqual([{ on: true }]);
    const name = page.getByRole("textbox", { name: "Your name" });
    await expect(name).toHaveValue("Sam");
    await name.fill("Sam Rivera");
    await page.getByRole("button", { name: "Save" }).click();
    expect(await calls(page, "meeting_user_name_set")).toEqual([{ name: "Sam Rivera" }]);
    // t7-vf-24: the button turns into "Saved"; focus stays in the field.
    await expect(name).toBeFocused();
    await page.getByRole("switch", { name: "Keep meeting audio" }).click();
    expect(await calls(page, "meeting_keep_audio_set")).toEqual([{ on: true }]);
  });
});

test.describe("Notepad", () => {
  const liveState = (): MockState => {
    const s = baseState();
    s.meetings.push({ id: 9, started_at: new Date(Date.now() - 65_000).toISOString(), ended_at: null, platform: "meet", title: "", status: "recording" });
    s.details[9] = { notes: "earlier notes", flags: [] };
    return s;
  };

  test("loads the live meeting's notes and saves typing once, 1 s after it stops", async ({ page }) => {
    await mockIpc(page, liveState());
    await page.goto("/src/notepad/index.html");
    const notes = page.getByRole("textbox", { name: "Notes" });
    await expect(notes).toHaveValue("earlier notes");
    await notes.press("End");
    await notes.pressSequentially("\nbudget ok", { delay: 20 });
    await page.waitForTimeout(400);
    expect(await calls(page, "meeting_notes_save")).toEqual([]);
    await expect.poll(() => calls(page, "meeting_notes_save"), { timeout: 3000 }).toEqual([{ id: 9, text: "earlier notes\nbudget ok" }]);
    await expect(page.getByRole("status").filter({ hasText: "Saved" })).toBeVisible();
  });

  test("the flag button and Ctrl+Enter call meeting_flag; the core's Flagged event shows the time", async ({ page }) => {
    await mockIpc(page, liveState());
    await page.goto("/src/notepad/index.html");
    await page.getByRole("button", { name: "Flag" }).click();
    await page.getByRole("textbox", { name: "Notes" }).press("Control+Enter");
    expect(await calls(page, "meeting_flag")).toHaveLength(2);
    await page.evaluate(() => (window as any).__emit("meeting", { type: "Flagged", at_ms: 272_000 }));
    await expect(page.getByText("Flagged 4:32")).toBeVisible();
  });

  test("shows the meeting clock; Stop asks once, then stops", async ({ page }) => {
    await mockIpc(page, liveState());
    await page.goto("/src/notepad/index.html");
    // Started 65 s before the page loaded: any 1:xx means the clock counts from the start.
    await expect(page.getByTestId("notepad-clock")).toHaveText(/Meeting time 1:[0-5]\d$/);
    await page.getByRole("button", { name: "Stop" }).click();
    expect(await calls(page, "meeting_stop")).toEqual([]);
    await page.getByRole("button", { name: "Stop meeting?" }).click();
    expect(await calls(page, "meeting_stop")).toHaveLength(1);
    await expect(page.getByText("No meeting is running.")).toBeVisible();
  });

  test("at 380 px the header fits: clock, flag and Stop on screen, nothing overflows", async ({ page }) => {
    await page.setViewportSize({ width: 380, height: 520 });
    await mockIpc(page, liveState());
    await page.goto("/src/notepad/index.html");
    await page.getByRole("button", { name: "Stop" }).click(); // the wider "Stop meeting?" state
    const header = page.locator("header");
    await expect(page.getByTestId("notepad-clock")).toBeVisible();
    const fits = await header.evaluate((h) => {
      const box = h.getBoundingClientRect();
      const kids = [...h.querySelectorAll("button, [data-testid=notepad-clock]")].map((k) => k.getBoundingClientRect());
      return {
        scroll: h.scrollWidth <= h.clientWidth && document.documentElement.scrollWidth <= 380,
        inside: kids.every((k) => k.left >= box.left - 0.5 && k.right <= box.right + 0.5),
      };
    });
    expect(fits).toEqual({ scroll: true, inside: true });
    await page.screenshot({ path: "test-results/notepad-380.png" });
  });

  test("t7-vf-01: words typed just before a stop elsewhere are saved to their own meeting", async ({ page }) => {
    await mockIpc(page, liveState());
    await page.goto("/src/notepad/index.html");
    const notes = page.getByRole("textbox", { name: "Notes" });
    await expect(notes).toHaveValue("earlier notes");
    await notes.press("End");
    await notes.pressSequentially(" last words", { delay: 10 });
    // Stopped from the keybind or the Meetings tab, inside the notepad's 1 s debounce.
    await page.evaluate(() => (window as any).__emit("meeting", { type: "Stopped", id: 9 }));
    await expect
      .poll(() => calls(page, "meeting_notes_save"), { timeout: 2000 })
      .toEqual([{ id: 9, text: "earlier notes last words" }]);
  });

  test("t7-vf-02: a failed save says so and is retried", async ({ page }) => {
    await mockIpc(page, liveState());
    await page.addInitScript(() => {
      const w = window as any;
      w.__failedSaves = 0;
      const invoke = w.__TAURI_INTERNALS__.invoke;
      w.__TAURI_INTERNALS__.invoke = async (cmd: string, args: unknown) => {
        if (cmd === "meeting_notes_save" && w.__failedSaves < 1) {
          w.__failedSaves += 1;
          throw "the disk is full";
        }
        return invoke(cmd, args);
      };
    });
    await page.goto("/src/notepad/index.html");
    const notes = page.getByRole("textbox", { name: "Notes" });
    await expect(notes).toHaveValue("earlier notes");
    await notes.press("End");
    await notes.pressSequentially("!", { delay: 10 });
    await expect(page.getByText("Not saved yet. Trying again…")).toBeVisible({ timeout: 3000 });
    await expect(page.getByRole("status").filter({ hasText: "Saved" })).toBeVisible({ timeout: 4000 });
    // One failed try, then the retry saved the text.
    expect(await page.evaluate(() => (window as any).__failedSaves)).toBe(1);
  });

  test("says so when no meeting is running", async ({ page }) => {
    await mockIpc(page, baseState());
    await page.goto("/src/notepad/index.html");
    await expect(page.getByText("No meeting is running.")).toBeVisible();
  });
});

// Design pass round 2 (VC L4, L6, L7), measured in the browser.
test.describe("Meetings tab, design pass round 2", () => {
  // The open meeting's title is the 28px page title (look review 1, item 4). A balanced wrap would
  // split a long one into short lines, so it wraps greedily and fills what whole words allow.
  const LONG = "Budget review with the finance team, the regional leads and the hiring panel";

  test("VC L4: at 720 px a long meeting title fills its column", async ({ page }) => {
    await page.setViewportSize({ width: 720, height: 720 });
    const s = baseState();
    s.meetings[1].title = LONG;
    await mockIpc(page, s);
    await openMeeting(page, LONG);
    const heading = page.getByRole("heading", { level: 1, name: LONG });
    await expect(heading).toBeVisible();
    const fill = await heading.evaluate((h) => {
      // The text's own line boxes (a range over the element would also return the button's box).
      const walk = document.createTreeWalker(h, NodeFilter.SHOW_TEXT);
      const rects: DOMRect[] = [];
      for (let n = walk.nextNode(); n; n = walk.nextNode()) {
        const range = document.createRange();
        range.selectNodeContents(n);
        rects.push(...Array.from(range.getClientRects()).filter((r) => r.width > 0));
      }
      const lines = new Set(rects.map((r) => Math.round(r.top))).size;
      const widest = Math.max(...rects.map((r) => r.width));
      return { lines, fill: widest / h.getBoundingClientRect().width };
    });
    expect(fill.lines, "the title wraps at 720").toBeGreaterThan(1);
    expect(fill.fill).toBeGreaterThan(0.65);
    expect(await heading.evaluate((h) => getComputedStyle(h).textWrapStyle)).not.toBe("balance");
  });

  test("VC L7: in dark, a flagged line's amber wash is 24%, so it reads warm", async ({ page }) => {
    await page.emulateMedia({ colorScheme: "dark" });
    await mockIpc(page, baseState());
    await openMeeting(page);
    await page.getByRole("tab", { name: "Transcript" }).click();
    const bg = await page.locator("li[data-flagged]").evaluate((li) => getComputedStyle(li).backgroundColor);
    // color-mix with transparent keeps amber's hue at 24% alpha.
    expect(bg).toMatch(/\/ 0\.24\)$/);
  });
});

// vc-dp-L8: a flagged line's timestamp stays readable on its amber wash, in both themes (WCAG AA,
// 4.5:1). The wash is composited over the ground on a canvas, so the ratio is the one on screen.
for (const scheme of ["dark", "light"] as const) {
  test(`vc-dp-L8: a flagged line's timestamp is at least 4.5:1 on its wash, ${scheme}`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme });
    await mockIpc(page, baseState());
    await openMeeting(page);
    await page.getByRole("tab", { name: "Transcript" }).click();
    const ratio = await page.locator("li[data-flagged]").evaluate((li) => {
      const time = li.querySelector(".meeting-line__time") as HTMLElement;
      // The nearest painted ground under the line.
      let ground: Element | null = li.parentElement;
      while (ground) {
        const bg = getComputedStyle(ground).backgroundColor;
        if (bg && !/rgba\(0, 0, 0, 0\)|^transparent$/.test(bg)) break;
        ground = ground.parentElement;
      }
      const ctx = document.createElement("canvas").getContext("2d")!;
      const paint = (...fills: string[]) => {
        ctx.clearRect(0, 0, 1, 1);
        for (const f of fills) {
          ctx.fillStyle = f;
          ctx.fillRect(0, 0, 1, 1);
        }
        return Array.from(ctx.getImageData(0, 0, 1, 1).data.slice(0, 3));
      };
      const lum = ([r, g, b]: number[]) => {
        const c = [r, g, b].map((v) => {
          const s = v / 255;
          return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
        });
        return 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
      };
      const groundBg = ground ? getComputedStyle(ground).backgroundColor : "white";
      const back = paint(groundBg, getComputedStyle(li).backgroundColor);
      const fore = paint(groundBg, getComputedStyle(li).backgroundColor, getComputedStyle(time).color);
      const [a, b] = [lum(fore), lum(back)].sort((x, y) => y - x);
      return (a + 0.05) / (b + 0.05);
    });
    expect(ratio).toBeGreaterThanOrEqual(4.5);
  });
}
