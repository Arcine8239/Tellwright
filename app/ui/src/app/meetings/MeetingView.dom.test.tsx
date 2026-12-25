// @vitest-environment happy-dom
// The meeting view in a real DOM (t7-vf-10c, t7-vf-31): the notepad may save a meeting's last words
// up to NOTES_GRACE after the stop, and the core says nothing when it does. Whichever tab is open,
// the view must read the notes again once the grace is over, and the notes field must stay read-only
// until that read has come back, so typing can't overwrite the notepad's last words.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const ENDED = "2026-11-29T09:45:00Z";
const at = (ms: number) => new Date(Date.parse(ENDED) + ms);

type Read = { gate?: Promise<void>; fail?: boolean };
const h = vi.hoisted(() => ({
  notes: "",
  endedAt: "",
  gets: 0,
  /** While set, meeting_get waits for it. */
  gate: null as Promise<void> | null,
  /** How the next reads behave, in order (then: at once, fine). */
  plan: [] as Read[],
  onMeeting: [] as ((e: { payload: unknown }) => void)[],
  status: "ready",
  capture: "browser",
  app: "Chrome" as string | null,
  echo: true,
  mic: true,
  silent: false,
  micName: null as string | null,
  micFallback: false,
  gaps: [] as { lost_ms: number; back_ms: number | null }[],
  micBlocked: false,
  micSilent: false,
  flags: [] as number[],
  segments: [] as { label: string; start_ms: number; end_ms: number; text: string }[],
  summary: "## Budget",
  /** d170: until when the audio is kept for a retry; undefined leaves the field out. */
  audioKeptUntil: null as string | null | undefined,
  /** vc-hunt-L1: why the summary failed, as the core stored it; undefined leaves the field out. */
  failure: null as string | null | undefined,
  /** Notes the view saved, in order (vc-hunt-H4). */
  saved: [] as string[],
  /** Meetings whose summary the view asked the core to retry (vc-hunt-M2). */
  retries: [] as number[],
  /** vc-hunt-H5: the meetings meeting_delete was asked to delete, its error if set, and onDeleted calls. */
  deletes: [] as number[],
  deleteError: null as string | null,
  /** vc-hunt-H5: where meeting_delete says it kept the notes (a drive with no Recycle Bin), if anywhere. */
  /** What meeting_delete says became of the notes (d183, d189), or null: in the Recycle Bin. */
  notesLeft: null as null | { type: "NoBin"; path: string } | { type: "BinOff"; path: string } | { type: "DeletedForGood" },
  deleted: [] as string[],
  /** The error meeting_summary_retry answers with (t7-vf-42), or null: it works. */
  retryError: null as string | null,
  /** work_mode_set calls, and the error it answers with, if any (t7-vf-29). */
  wmSets: 0,
  wmError: null as string | null,
  /** What work_mode_get says (vb-m29-L1). */
  workMode: true,
  onWorkMode: [] as ((e: { payload: unknown }) => void)[],
}));

vi.mock("@/bindings", () => ({
  commands: {
    workModeGet: async () => ({ status: "ok", data: h.workMode }),
    workModeSet: async () => {
      h.wmSets += 1;
      return h.wmError ? { status: "error", error: h.wmError } : { status: "ok", data: null };
    },
  },
  events: {
    meeting: {
      listen: async (fn: (e: { payload: unknown }) => void) => {
        h.onMeeting.push(fn);
        return () => {
          h.onMeeting = h.onMeeting.filter((f) => f !== fn);
        };
      },
    },
  },
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, fn: (e: { payload: unknown }) => void) => {
    if (name !== "work-mode") return () => {};
    h.onWorkMode.push(fn);
    return () => {
      h.onWorkMode = h.onWorkMode.filter((f) => f !== fn);
    };
  },
}));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: async () => {} }));
vi.mock("@/ipc", () => ({
  ipc: {
    meeting: {
      meetingGet: async (id: number) => {
        h.gets += 1;
        const notes = h.notes;
        const read = h.plan.shift() ?? {};
        if (h.gate) await h.gate;
        if (read.gate) await read.gate;
        if (read.fail) return { status: "error", error: "database is locked" };
        return {
          status: "ok",
          data: {
            meeting: {
              id,
              started_at: "2026-11-29T09:00:00Z",
              ended_at: h.endedAt,
              platform: "meet",
              title: "Budget review",
              status: h.status,
              ...(h.failure === undefined ? {} : { failure: h.failure }),
            },
            speakers: [],
            flags: h.flags,
            segments: h.segments,
            notes,
            transcript: "",
            summary: h.summary,
            dropped_frames: 0,
            capture: h.capture,
            capture_app: h.app,
            echo_cancelled: h.echo,
            mic_recorded: h.mic,
            call_silent: h.silent,
            mic_name: h.micName,
            mic_fallback: h.micFallback,
            mic_gaps: h.gaps,
            mic_blocked: h.micBlocked,
            mic_silent: h.micSilent,
            ...(h.audioKeptUntil === undefined ? {} : { audio_kept_until: h.audioKeptUntil }),
          },
        };
      },
      // As the core does: the notes are written, and later reads return them.
      meetingNotesSet: async (_id: number, text: string) => {
        h.saved.push(text);
        h.notes = text;
        return { status: "ok", data: null };
      },
      meetingSummaryRetry: async (id: number) => {
        h.retries.push(id);
        if (h.retryError) return { status: "error", error: h.retryError };
        return { status: "ok", data: null };
      },
      meetingDelete: async (id: number) => {
        h.deletes.push(id);
        return h.deleteError ? { status: "error", error: h.deleteError } : { status: "ok", data: h.notesLeft };
      },
    },
  },
}));

import { MeetingView } from "./MeetingView";

let root: Root;
let host: HTMLElement;
const textbox = () => host.querySelector("textarea");
const tab = (name: string) =>
  [...host.querySelectorAll<HTMLButtonElement>('[role="tab"]')].find((b) => b.textContent?.includes(name))!;
const flush = () => act(async () => {});
const later = () => {
  let release!: () => void;
  const gate = new Promise<void>((r) => (release = r));
  return { gate, release };
};
const emit = (payload: unknown) => act(() => h.onMeeting.forEach((fn) => fn({ payload })));
const advance = (ms: number) =>
  act(async () => {
    vi.advanceTimersByTime(ms);
  });
const type = (value: string) =>
  act(async () => {
    const area = textbox()!;
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(area, value);
    area.dispatchEvent(new Event("input", { bubbles: true }));
  });
const button = (text: string) => [...host.querySelectorAll("button")].find((b) => b.textContent === text);

beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({ lng: "en", resources: { en: { translation: en } } });
});

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
  h.notes = "1. budget";
  h.endedAt = ENDED;
  h.gets = 0;
  h.gate = null;
  h.plan = [];
  h.onMeeting = [];
  h.status = "ready";
  h.capture = "browser";
  h.app = "Chrome";
  h.echo = true;
  h.mic = true;
  h.silent = false;
  h.micName = null;
  h.micFallback = false;
  h.gaps = [];
  h.micBlocked = false;
  h.micSilent = false;
  h.flags = [];
  h.segments = [];
  h.summary = "## Budget";
  h.audioKeptUntil = null;
  h.failure = null;
  h.saved = [];
  h.retries = [];
  h.deletes = [];
  h.deleteError = null;
  h.notesLeft = null;
  h.deleted = [];
  h.retryError = null;
  h.wmSets = 0;
  h.wmError = null;
  h.workMode = true;
  h.onWorkMode = [];
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.useRealTimers();
});

const open = async () => {
  act(() =>
    root.render(
      <MeetingView
        id={3}
        onChanged={() => {}}
        onDeleted={(note: string) => {
          h.deleted.push(note);
        }}
      />,
    ),
  );
  await flush();
};

describe("MeetingView notes after a stop (t7-vf-10c, t7-vf-31)", () => {
  it("on the default Summary tab, reads the notes again when the grace ends", async () => {
    vi.setSystemTime(at(2_000));
    await open();
    h.notes = "1. budget\n2. last words"; // the notepad's grace save: no event
    await advance(10_000);
    act(() => tab("Your notes").click());
    await flush();
    expect(textbox()?.value).toBe("1. budget\n2. last words");
  });

  it("reads them again even when the Notes tab was opened and left inside the grace", async () => {
    vi.setSystemTime(at(2_000));
    await open();
    act(() => tab("Your notes").click());
    expect(textbox()).toBeNull();
    act(() => tab("Summary").click());
    h.notes = "1. budget\n2. last words";
    await advance(10_000);
    act(() => tab("Your notes").click());
    await flush();
    expect(textbox()?.value).toBe("1. budget\n2. last words");
  });

  it("keeps the field read-only until that read has come back", async () => {
    vi.setSystemTime(at(2_000));
    await open();
    act(() => tab("Your notes").click());
    let release!: () => void;
    h.gate = new Promise((r) => (release = r));
    h.notes = "1. budget\n2. last words";
    await advance(10_000);
    expect(h.gets).toBe(2);
    expect(textbox()).toBeNull();
    h.gate = null;
    release();
    await flush();
    expect(textbox()?.value).toBe("1. budget\n2. last words");
  });

  it("opens a meeting that ended long ago for editing at once, with one read", async () => {
    vi.setSystemTime(at(60_000));
    await open();
    act(() => tab("Your notes").click());
    expect(textbox()?.value).toBe("1. budget");
    expect(h.gets).toBe(1);
  });

  it("t7-vf-35: a failed read after the grace is tried again, and the banner offers Retry", async () => {
    vi.setSystemTime(at(2_000));
    await open();
    act(() => tab("Your notes").click());
    h.plan = [{ fail: true }];
    h.notes = "1. budget\n2. last words";
    await advance(10_000);
    expect(h.gets).toBe(2);
    expect(textbox()).toBeNull();
    expect([...host.querySelectorAll("button")].some((b) => b.textContent === "Try again")).toBe(true);
    await advance(5_000);
    expect(h.gets).toBe(3);
    expect(textbox()?.value).toBe("1. budget\n2. last words");
  });

  it("t7-vf-37: a good read is kept when a newer one fails", async () => {
    vi.setSystemTime(at(2_000));
    await open();
    act(() => tab("Your notes").click());
    const slow = later();
    h.plan = [{ gate: slow.gate }, { fail: true }];
    h.notes = "1. budget\n2. last words";
    await advance(10_000); // the post-grace read, still on its way
    await emit({ type: "SummaryReady", id: 3 }); // a newer read, which fails
    await flush();
    slow.release();
    await flush();
    expect(textbox()?.value).toBe("1. budget\n2. last words");
  });

  it("t7-vf-37: an older read failing late doesn't put an error over newer data", async () => {
    vi.setSystemTime(at(60_000));
    const slow = later();
    h.plan = [{}, { gate: slow.gate, fail: true }];
    await open();
    await emit({ type: "SummaryReady", id: 3 }); // older, slow, fails
    await emit({ type: "SummaryReady", id: 3 }); // newer, fine
    await flush();
    slow.release();
    await flush();
    expect(host.textContent).not.toContain("Couldn't open this meeting");
    expect(host.querySelector('[role="tab"]')).not.toBeNull();
  });

  it("t7-vf-37: an older read that lands after a newer one doesn't bring back older notes", async () => {
    vi.setSystemTime(at(60_000));
    await open();
    act(() => tab("Your notes").click());
    const slow = later();
    h.plan = [{ gate: slow.gate }];
    await emit({ type: "SummaryReady", id: 3 }); // older: reads "1. budget", lands late
    h.notes = "1. budget\n2. hiring";
    await emit({ type: "SummaryReady", id: 3 }); // newer
    await flush();
    expect(textbox()?.value).toBe("1. budget\n2. hiring");
    slow.release();
    await flush();
    expect(textbox()?.value).toBe("1. budget\n2. hiring");
  });

  it("t7-vf-41: an older read landing after a newer one failed keeps that failure and its Retry", async () => {
    vi.setSystemTime(at(60_000));
    await open();
    const slow = later();
    h.plan = [{ gate: slow.gate }, { fail: true }];
    await emit({ type: "SummaryReady", id: 3 }); // older: fine, lands late
    await emit({ type: "SummaryReady", id: 3 }); // newer: fails
    await flush();
    const retry = () => [...host.querySelectorAll("button")].some((b) => b.textContent === "Try again");
    expect(host.textContent).toContain("Couldn't open this meeting");
    expect(retry()).toBe(true);
    slow.release();
    await flush();
    expect(host.textContent).toContain("Couldn't open this meeting");
    expect(retry()).toBe(true);
  });

  it("t7-vf-36: a clock that steps back inside the grace still ends with a final read", async () => {
    vi.setSystemTime(at(2_000));
    await open();
    await advance(3_000);
    vi.setSystemTime(at(0)); // the wall clock steps back 5 s
    h.notes = "1. budget\n2. last words";
    for (let i = 0; i < 6; i++) await advance(5_000); // each read settles before the next timer
    act(() => tab("Your notes").click());
    expect(textbox()?.value).toBe("1. budget\n2. last words");
  });

  it("t7-vf-39: an ended_at that can't be read doesn't lock the notes", async () => {
    h.endedAt = "not a time";
    vi.setSystemTime(at(2_000));
    await open();
    act(() => tab("Your notes").click());
    expect(textbox()?.value).toBe("1. budget");
  });

  it("t7-vf-40b: the core's own time format; a meeting event inside the grace doesn't end it early", async () => {
    h.endedAt = "2026-11-29T09:45:00.123456789+00:00";
    vi.setSystemTime(at(2_000));
    await open();
    act(() => tab("Your notes").click());
    await emit({ type: "SummaryReady", id: 3 });
    await flush();
    expect(h.gets).toBe(2);
    expect(textbox()).toBeNull();
    h.notes = "1. budget\n2. last words";
    await advance(10_000);
    expect(textbox()?.value).toBe("1. budget\n2. last words");
  });

});

describe("MeetingView says what the recording holds (VB H1, M1)", () => {
  const warnings = () => [...host.querySelectorAll('[role="status"]')].map((n) => n.textContent ?? "");

  it("names the recorded browser and says all its tabs were recorded, with no warning", async () => {
    vi.setSystemTime(at(60_000));
    await open();
    // VC L5: a finished meeting says what it recorded, in the past tense.
    expect(host.querySelector('[data-testid="capture-source"]')?.textContent).toBe(
      "Recorded call audio from Chrome (all tabs): sound from any other tab in Chrome went into the transcript too.",
    );
    expect(warnings().join(" ")).not.toMatch(/all the sound|echo cancellation|heard the call/);
  });

  it("warns when everything but Tellwright was recorded, and when the mic had no echo cancellation", async () => {
    h.capture = "all_but_whisper";
    h.app = null;
    h.echo = false;
    vi.setSystemTime(at(60_000));
    await open();
    const text = warnings().join(" ");
    expect(text).toContain("recorded all the sound on your PC except Tellwright");
    expect(text).toContain("Your mic had no echo cancellation");
  });

  // VC L5: never the present tense for a finished meeting (another one may be recording now);
  // the meeting being recorded keeps it.
  it("says what a finished meeting recorded in the past tense, and a live one in the present", async () => {
    h.mic = false;
    vi.setSystemTime(at(60_000));
    await open();
    const done = host.textContent ?? "";
    expect(done).toContain("Recorded call audio from Chrome");
    expect(done).toContain("Your mic wasn't recorded");
    expect(done).not.toMatch(/Recording call audio|isn't being recorded|records all the sound/);

    act(() => root.unmount());
    root = createRoot(host);
    h.status = "recording";
    await open();
    const live = host.textContent ?? "";
    expect(live).toContain("Recording call audio from Chrome");
    expect(live).toContain("Your mic isn't being recorded");
  });

  it("warns while recording when the core says the call went silent", async () => {
    h.status = "recording";
    vi.setSystemTime(at(60_000));
    await open();
    await emit({ type: "CallSilent", id: 4 }); // another meeting
    expect(warnings().join(" ")).not.toContain("hasn't heard the call");
    await emit({ type: "CallSilent", id: 3 });
    expect(warnings().join(" ")).toContain("Tellwright hasn't heard the call for a while. If the others' audio stopped, check the call's browser tab.");
  });

  it("VB M-2: a silent call the core kept is still said when the view opens later", async () => {
    h.status = "recording";
    h.silent = true;
    vi.setSystemTime(at(60_000));
    await open();
    expect(warnings().join(" ")).toContain("Tellwright hasn't heard the call for a while. If the others' audio stopped, check the call's browser tab.");
  });

  it("VB M-1: a live meeting whose source isn't known says so", async () => {
    h.status = "recording";
    h.capture = "none";
    h.app = null;
    vi.setSystemTime(at(60_000));
    await open();
    expect(warnings().join(" ")).toContain("can't tell what this meeting is recording");
  });

  it("M3: without a mic, says only the call is recorded (and not the echo warning)", async () => {
    h.mic = false;
    h.echo = false;
    vi.setSystemTime(at(60_000));
    await open();
    const text = warnings().join(" ");
    expect(text).toContain("Your mic wasn't recorded");
    expect(text).not.toContain("no echo cancellation");
  });
});

// Decision 78 (d): meetings record the mic picked in Settings; when it wasn't connected, the
// meeting says, in one line, which mic it recorded instead.
describe("the mic a meeting recorded (decision 78 (d))", () => {
  it("says which mic stood in when the Settings mic wasn't connected, in the past tense once finished", async () => {
    h.micFallback = true;
    h.micName = "Microphone (Realtek(R) Audio)";
    await open();
    const line = host.querySelector('[data-testid="mic-fallback"]');
    expect(line?.textContent).toBe(en.meetings.capture.past.micFallback.replace("{{name}}", "Microphone (Realtek(R) Audio)"));
    expect(line?.textContent).toContain("recorded with");
  });

  it("says it in the present tense while the meeting is live", async () => {
    h.micFallback = true;
    h.micName = "Microphone (Realtek(R) Audio)";
    h.status = "recording";
    await open();
    const line = host.querySelector('[data-testid="mic-fallback"]');
    expect(line?.textContent).toBe(en.meetings.capture.micFallback.replace("{{name}}", "Microphone (Realtek(R) Audio)"));
  });

  it("names the Windows default when the stand-in had no name", async () => {
    h.micFallback = true;
    await open();
    expect(host.querySelector('[data-testid="mic-fallback"]')?.textContent).toBe(en.meetings.capture.past.micFallbackDefault);
  });

  it("names the Windows default in the present tense while live", async () => {
    h.micFallback = true;
    h.status = "recording";
    await open();
    expect(host.querySelector('[data-testid="mic-fallback"]')?.textContent).toBe(en.meetings.capture.micFallbackDefault);
  });

  it("says nothing when the meeting recorded the mic picked in Settings", async () => {
    h.micName = "Headset Microphone (Jabra)";
    await open();
    expect(host.querySelector('[data-testid="mic-fallback"]')).toBeNull();
  });
});

// M3 (the live #11 meeting): a flag pressed at 0:22 shows a quiet "Flagged at 0:22" row at its
// press time; the 0:02 line it covers keeps its highlight.
describe("a flag in the transcript (M3)", () => {
  it("shows a marker row at the flag's own press time, after the line it covers", async () => {
    h.flags = [22_000];
    h.segments = [
      { label: "S0", start_ms: 2_000, end_ms: 3_000, text: "Yeah." },
      { label: "S0", start_ms: 40_000, end_ms: 41_000, text: "Later." },
    ];
    await open();
    act(() => tab("Transcript").click());
    await flush();
    const rows = [...host.querySelectorAll("ol > li")];
    expect(rows.map((r) => r.getAttribute("data-testid") ?? r.querySelector("p")?.textContent?.trim())).toEqual([
      "S0 Yeah.",
      "flag-mark",
      "S0 Later.",
    ]);
    expect(rows[1].textContent).toBe(en.meetings.flagMark.replace("{{time}}", "0:22"));
    expect(rows[0].hasAttribute("data-flagged")).toBe(true);
    expect(rows[2].hasAttribute("data-flagged")).toBe(false);
  });

  // vc-hunt-L30 b: a flagged line's only mark was a hidden icon (and a wash); a screen reader says it.
  it("says a flagged line is flagged, in words a screen reader reads", async () => {
    h.flags = [22_000];
    h.segments = [
      { label: "S0", start_ms: 2_000, end_ms: 3_000, text: "Yeah." },
      { label: "S0", start_ms: 40_000, end_ms: 41_000, text: "Later." },
    ];
    await open();
    act(() => tab("Transcript").click());
    await flush();
    const lines = [...host.querySelectorAll("ol > li:not([data-testid='flag-mark'])")];
    expect(lines).toHaveLength(2);
    const cue = (li: Element) => [...li.querySelectorAll(".sr-only")].map((s) => s.textContent?.trim());
    expect(typeof en.meetings.flaggedLine).toBe("string");
    expect(cue(lines[0])).toContain(en.meetings.flaggedLine);
    expect(cue(lines[1])).not.toContain(en.meetings.flaggedLine);
  });
});

// vc-hunt-H5 (ruling d171): a meeting can be deleted from its page, after a confirm that names it and
// says what is deleted for good and what goes to the Recycle Bin. Cancel is the default; a meeting
// being recorded or summed up can't be deleted, and says why; a failure shows the core's message,
// which names the file that couldn't be deleted.
describe("deleting a meeting (vc-hunt-H5)", () => {
  const copy = en.meetings.delete;
  const button = (text: string) => [...document.querySelectorAll("button")].find((b) => b.textContent === text);
  const dialog = () => document.querySelector<HTMLElement>('[role="dialog"]');

  it("asks first, naming the meeting and what is deleted and recycled, with Cancel focused", async () => {
    vi.setSystemTime(at(60_000));
    await open();
    expect(dialog()).toBeNull();
    act(() => button(copy.button)!.click());
    const d = dialog()!;
    expect(d.textContent).toContain(copy.title.replace("{{title}}", "Budget review"));
    expect(d.textContent).toContain(copy.gone);
    expect(d.textContent).toContain(copy.recycled);
    expect(document.activeElement?.textContent).toBe(copy.cancel);
    act(() => button(copy.cancel)!.click());
    await flush();
    expect(dialog()).toBeNull();
    expect(h.deletes).toEqual([]);
    expect(h.deleted).toEqual([]);
  });

  it("Escape closes the confirm without deleting", async () => {
    vi.setSystemTime(at(60_000));
    await open();
    act(() => button(copy.button)!.click());
    act(() => {
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    await flush();
    expect(dialog()).toBeNull();
    expect(h.deletes).toEqual([]);
  });

  it("deletes once confirmed, then goes back to the list", async () => {
    vi.setSystemTime(at(60_000));
    await open();
    act(() => button(copy.button)!.click());
    act(() => button(copy.confirm)!.click());
    await flush();
    expect(h.deletes).toEqual([3]);
    expect(h.deleted).toEqual([copy.done]);
  });

  it("says where the notes were kept when their drive has no Recycle Bin", async () => {
    const kept = "E:\\Meetings\\2026-11-29-1900\\notes.md";
    h.notesLeft = { type: "NoBin", path: kept };
    vi.setSystemTime(at(60_000));
    await open();
    act(() => button(copy.button)!.click());
    act(() => button(copy.confirm)!.click());
    await flush();
    expect(h.deletes).toEqual([3]);
    expect(h.deleted).toEqual([copy.notesKept.replace("{{path}}", kept)]);
  });

  // d189 L3: the Recycle Bin is off for the notes' drive and Windows asked first.
  it("says where the notes were kept when the user wouldn't delete them for good", async () => {
    const kept = "D:\\Meetings\\2026-11-29-1900\\notes.md";
    h.notesLeft = { type: "BinOff", path: kept };
    vi.setSystemTime(at(60_000));
    await open();
    act(() => button(copy.button)!.click());
    act(() => button(copy.confirm)!.click());
    await flush();
    expect(h.deleted).toEqual([
      "Meeting deleted. Your notes were kept at " + kept + ": the Recycle Bin is off for that drive.",
    ]);
  });

  it("says the notes were deleted for good when the user said yes to that", async () => {
    h.notesLeft = { type: "DeletedForGood" };
    vi.setSystemTime(at(60_000));
    await open();
    act(() => button(copy.button)!.click());
    act(() => button(copy.confirm)!.click());
    await flush();
    expect(h.deleted).toEqual([
      "Meeting deleted. Your notes were deleted for good, as you chose: the Recycle Bin is off for that drive.",
    ]);
  });

  it("shows the core's error naming the file, and keeps the meeting open", async () => {
    h.deleteError =
      "Couldn't delete C:\\Users\\me\\Documents\\Whisper\\meetings\\2026-11-29-1900\\summary.md, so the meeting is kept: Access is denied. (os error 5)";
    vi.setSystemTime(at(60_000));
    await open();
    act(() => button(copy.button)!.click());
    act(() => button(copy.confirm)!.click());
    await flush();
    expect(h.deletes).toEqual([3]);
    expect(h.deleted).toEqual([]);
    expect(dialog()).toBeNull();
    const alert = [...host.querySelectorAll('[role="alert"]')].map((n) => n.textContent ?? "").join(" ");
    expect(alert).toContain(h.deleteError);
    expect(host.querySelector('[role="tab"]')).not.toBeNull();
  });

  for (const [status, reason] of [
    ["recording", copy.recording],
    ["processing", copy.summaryRunning],
    ["waiting", copy.summaryRunning],
  ] as const) {
    it(`can't be deleted while ${status}, and says why`, async () => {
      h.status = status;
      vi.setSystemTime(at(60_000));
      await open();
      const b = button(copy.button)!;
      expect(b.disabled).toBe(true);
      expect(document.getElementById(b.getAttribute("aria-describedby") ?? "")?.textContent).toBe(reason);
      act(() => b.click());
      expect(dialog()).toBeNull();
    });
  }

  for (const status of ["ready", "failed", "unfinished"]) {
    it(`can be deleted once ${status}`, async () => {
      h.status = status;
      vi.setSystemTime(at(60_000));
      await open();
      expect(button(copy.button)!.disabled).toBe(false);
    });
  }
});

// vc-hunt-H4: the Notes tab mounts only while shown. Notes typed there must still be there after a
// tab switch, and the old text must never be saved over them.
describe("notes typed on the Notes tab survive a tab switch (vc-hunt-H4)", () => {
  it("flushes the pending save when the tab is left, and shows the typed notes on return", async () => {
    vi.setSystemTime(at(60_000));
    await open();
    act(() => tab("Your notes").click());
    await type("1. budget\n2. typed");
    act(() => tab("Summary").click()); // before the save's debounce
    await flush();
    expect(h.saved).toEqual(["1. budget\n2. typed"]);
    act(() => tab("Your notes").click());
    await flush();
    expect(textbox()?.value).toBe("1. budget\n2. typed");
    await type("1. budget\n2. typed\n3. more");
    await advance(1_000);
    expect(h.saved).toEqual(["1. budget\n2. typed", "1. budget\n2. typed\n3. more"]);
  });

  it("shows notes saved after the debounce when the tab is opened again", async () => {
    vi.setSystemTime(at(60_000));
    await open();
    act(() => tab("Your notes").click());
    await type("1. budget\n2. typed");
    await advance(1_000);
    expect(h.saved).toEqual(["1. budget\n2. typed"]);
    act(() => tab("Transcript").click());
    act(() => tab("Your notes").click());
    await flush();
    expect(textbox()?.value).toBe("1. budget\n2. typed");
  });

  it("a read asked before the save, landing after it, doesn't bring the old notes back", async () => {
    vi.setSystemTime(at(60_000));
    await open();
    act(() => tab("Your notes").click());
    const slow = later();
    h.plan = [{ gate: slow.gate }];
    await emit({ type: "SummaryReady", id: 3 }); // reads "1. budget", lands late
    await type("1. budget\n2. typed");
    act(() => tab("Summary").click());
    await flush();
    slow.release();
    await flush();
    act(() => tab("Your notes").click());
    await flush();
    expect(textbox()?.value).toBe("1. budget\n2. typed");
    expect(h.saved).toEqual(["1. budget\n2. typed"]);
  });
});

// vc-hunt-M2: the core retries an interrupted (unfinished) meeting's summary as it does a failed one,
// so the page offers it too, saying that it finishes the summary.
describe("an interrupted meeting's summary can be finished (vc-hunt-M2)", () => {
  it("says the summary wasn't written and offers to finish it", async () => {
    h.status = "unfinished";
    h.summary = "";
    vi.setSystemTime(at(60_000));
    await open();
    expect(host.textContent).not.toContain("The summary is being written");
    const finish = button("Finish the summary");
    expect(finish, "Finish the summary is offered").toBeDefined();
    await act(async () => finish!.click());
    expect(h.retries).toEqual([3]);
  });

  it("still offers Try again for a failed summary", async () => {
    h.status = "failed";
    h.summary = "";
    vi.setSystemTime(at(60_000));
    await open();
    await act(async () => button("Try again")!.click());
    expect(h.retries).toEqual([3]);
  });
});

// t7-vf-42, t7-vf-43: what a failed read and a failed action each say, and when reads stop.
describe("failed reads and failed actions (t7-vf-42, t7-vf-43)", () => {
  it("t7-vf-42: a failed action doesn't cover a failed read, and doesn't borrow its Retry", async () => {
    h.status = "unfinished";
    h.summary = "";
    vi.setSystemTime(at(60_000));
    await open();
    h.plan = [{ fail: true }];
    await emit({ type: "SummaryReady", id: 3 });
    await flush();
    expect(host.textContent).toContain("Couldn't open this meeting");
    h.retryError = "database is locked";
    await act(async () => button("Finish the summary")!.click());
    // Both are told, apart: the read still failed, and the summary didn't restart.
    expect(host.textContent).toContain("Couldn't open this meeting");
    expect(host.textContent).toContain("Couldn't restart the summary");
    // Retry belongs to the read: one, not one more for the action.
    expect([...host.querySelectorAll("button")].filter((b) => b.textContent === "Try again")).toHaveLength(1);
  });

  it("t7-vf-43: reads that keep failing are tried again a few times and then left to the Try again button", async () => {
    vi.setSystemTime(at(2_000));
    await open();
    h.plan = Array.from({ length: 50 }, () => ({ fail: true }));
    for (let i = 0; i < 40; i++) await advance(30_000);
    // The first read, then five automatic tries.
    expect(h.gets).toBe(6);
    expect(host.textContent).toContain("Couldn't open this meeting");
    // The button still works, and a read that lands ends it.
    h.plan = [];
    await act(async () => button("Try again")!.click());
    await flush();
    expect(h.gets).toBe(7);
    expect(host.textContent).not.toContain("Couldn't open this meeting");
  });
});

// t7-vf-29: the button's own path, now that work_mode_set is in the bindings.
describe("the Turn on work mode button asks the core (t7-vf-29)", () => {
  const turnOn = () => [...host.querySelectorAll("button")].find((b) => b.textContent?.includes("Turn on work mode"));
  const waitingWithWorkModeOff = async () => {
    h.status = "waiting";
    h.summary = "";
    h.workMode = false;
    vi.setSystemTime(at(60_000));
    await open();
  };

  it("asks the core once when it is clicked", async () => {
    await waitingWithWorkModeOff();
    await act(async () => turnOn()!.click());
    expect(h.wmSets).toBe(1);
  });

  it("shows the progress the core reports", async () => {
    await waitingWithWorkModeOff();
    act(() => h.onWorkMode.forEach((fn) => fn({ payload: { state: "Loading", cause: "user", error: null } })));
    expect(host.textContent).toContain("Turning on work mode");
  });

  it("says a refusal in the app's words, and the button is there again", async () => {
    h.wmError = "refused: no model at models/x.gguf";
    await waitingWithWorkModeOff();
    await act(async () => turnOn()!.click());
    expect(host.textContent).toContain("Work mode couldn't start");
    expect(host.textContent).not.toContain("x.gguf");
    expect(turnOn()).toBeDefined();
  });
});

// t7-vf-28: the failure notice of "Turn on work mode" is our sentence; the core's text goes to the log.
describe("a work mode that can't start (t7-vf-28)", () => {
  it("says so in the app's words, without the core's own text", async () => {
    h.status = "waiting";
    h.summary = "";
    h.workMode = false;
    vi.setSystemTime(at(60_000));
    await open();
    act(() =>
      h.onWorkMode.forEach((fn) =>
        fn({ payload: { state: "Off", cause: "user", error: "llama-server exited: models/gemma.gguf not found" } }),
      ),
    );
    expect(host.textContent).toContain("Work mode couldn't start");
    expect(host.textContent).not.toContain("llama-server");
    expect(host.textContent).not.toContain("gemma.gguf");
  });
});

// Ruling d170: a failed or interrupted meeting keeps its audio for a retry, for 30 days at most, and
// the meeting's page says so and until when.
describe("the audio kept for a retry (d170)", () => {
  it("says until when the audio is kept for a retry", async () => {
    h.status = "failed";
    h.summary = "";
    h.audioKeptUntil = "2026-12-29T09:45:00Z";
    vi.setSystemTime(at(60_000));
    await open();
    const date = new Intl.DateTimeFormat("en", { dateStyle: "medium" }).format(new Date("2026-12-29T09:45:00Z"));
    expect(host.querySelector('[data-testid="audio-kept"]')?.textContent).toBe(`The audio is kept for a retry until ${date}.`);
  });

  it("says nothing when no audio is kept for a retry", async () => {
    vi.setSystemTime(at(60_000));
    await open();
    expect(host.querySelector('[data-testid="audio-kept"]')).toBeNull();
    expect(host.textContent).not.toContain("kept for a retry");
  });

  it("says nothing when the core doesn't send the field", async () => {
    h.audioKeptUntil = undefined;
    vi.setSystemTime(at(60_000));
    await open();
    expect(host.querySelector('[data-testid="audio-kept"]')).toBeNull();
  });
});

// vc-hunt-L1: a failed or interrupted summary says why, from the reason the core stored (row.failure).
describe("why a summary failed (vc-hunt-L1)", () => {
  it("shows the stored reason in a failed summary's notice", async () => {
    h.status = "failed";
    h.summary = "";
    h.failure = "The summary model ran out of memory";
    vi.setSystemTime(at(60_000));
    await open();
    const reason = host.querySelector('[data-testid="summary-failure"]');
    expect(reason?.textContent).toBe("Reason: The summary model ran out of memory");
    expect(reason?.closest('[role="alert"]')?.textContent).toContain(en.meetings.summaryFailed);
    expect(button("Try again")).toBeDefined();
  });

  it("shows it in an interrupted summary's notice too", async () => {
    h.status = "unfinished";
    h.summary = "";
    h.failure = "Tellwright closed while the summary was written";
    vi.setSystemTime(at(60_000));
    await open();
    const reason = host.querySelector('[data-testid="summary-failure"]');
    expect(reason?.textContent).toBe("Reason: Tellwright closed while the summary was written");
    expect(reason?.closest('[role="status"]')?.textContent).toContain(en.meetings.summaryUnfinished);
  });

  it("says no reason when none is stored", async () => {
    h.status = "failed";
    h.summary = "";
    vi.setSystemTime(at(60_000));
    await open();
    expect(host.textContent).toContain(en.meetings.summaryFailed);
    expect(host.querySelector('[data-testid="summary-failure"]')).toBeNull();
    expect(host.textContent).not.toContain("Reason:");
  });

  it("says no reason when the core doesn't send the field", async () => {
    h.status = "failed";
    h.summary = "";
    h.failure = undefined;
    vi.setSystemTime(at(60_000));
    await open();
    expect(host.querySelector('[data-testid="summary-failure"]')).toBeNull();
  });
});

// VC L29: a screen reader hears what happens to the meeting. One live region stays mounted while the
// status changes (the summary turning ready no longer swaps it for a plain div), and it says when the
// recording starts and stops and when the summary is ready. Opening a finished meeting says nothing.
describe("MeetingView announces the meeting's changes in one live region (VC L29)", () => {
  const region = () => host.querySelector<HTMLElement>('[data-testid="meeting-announce"]');

  it("keeps the same live region when the summary turns ready, and says it is ready", async () => {
    vi.setSystemTime(at(60_000));
    h.status = "processing";
    h.summary = "";
    await open();
    const live = region();
    expect(live?.getAttribute("role")).toBe("status");
    expect(live?.textContent).toBe("");
    h.status = "ready";
    h.summary = "## Budget";
    await emit({ type: "SummaryReady", id: 3 });
    await flush();
    expect(region()).toBe(live);
    expect(live?.isConnected).toBe(true);
    expect(live?.textContent).toBe("The summary is ready.");
  });

  it("says the meeting is recording, then that the recording stopped", async () => {
    vi.setSystemTime(at(60_000));
    h.status = "recording";
    h.endedAt = "";
    h.summary = "";
    await open();
    expect(region()?.textContent).toBe("Recording this meeting.");
    h.status = "processing";
    h.endedAt = ENDED;
    await emit({ type: "Stopped", id: 3 });
    await flush();
    expect(region()?.textContent).toBe("Recording stopped.");
  });

  it("says nothing when a finished meeting is opened", async () => {
    vi.setSystemTime(at(60_000));
    await open();
    expect(region()?.getAttribute("role")).toBe("status");
    expect(region()?.textContent).toBe("");
  });
});

describe("the Turn on work mode button of a waiting meeting (vb-m29-L1)", () => {
  const button = () => [...host.querySelectorAll("button")].find((b) => b.textContent?.includes("Turn on work mode"));
  const workMode = (state: "Off" | "Loading" | "On") =>
    act(() => h.onWorkMode.forEach((fn) => fn({ payload: { state, cause: "user", error: null } })));

  it("isn't shown while work mode is on: the meeting is waiting its turn (vc-hunt-M29)", async () => {
    h.status = "waiting";
    h.summary = "";
    h.workMode = true;
    vi.setSystemTime(at(60_000));
    await open();
    expect(host.textContent).toContain("The summary is waiting.");
    expect(button()).toBeUndefined();
  });

  it("is shown while work mode is off, and goes once work mode turns on", async () => {
    h.status = "waiting";
    h.summary = "";
    h.workMode = false;
    vi.setSystemTime(at(60_000));
    await open();
    expect(button()).toBeDefined();
    await workMode("On");
    expect(button()).toBeUndefined();
    await workMode("Off");
    expect(button()).toBeDefined();
  });
});

describe("MeetingView says what happened to the mic (PR-2)", () => {
  const text = () => host.textContent ?? "";

  it("says in the past tense that the mic was lost, and that it sent only silence", async () => {
    h.gaps = [{ lost_ms: 65_000, back_ms: null }];
    h.micSilent = true;
    await open();
    expect(text()).toContain("Tellwright lost your mic at 1:05");
    expect(text()).toContain("so your voice wasn't recorded after that.");
    expect(text()).toContain("Your mic sent only silence");
  });

  it("names the stretch missed and the mic it was back on, in the past tense", async () => {
    h.gaps = [{ lost_ms: 65_000, back_ms: 90_000 }];
    h.micName = "Jabra Headset";
    await open();
    expect(text()).toContain("Your mic wasn't recorded from 1:05 to 1:30.");
    expect(text()).toContain("Your mic was back from 1:30, recorded with Jabra Headset.");
  });

  it("says Windows was blocking the mic", async () => {
    h.mic = false;
    h.micBlocked = true;
    await open();
    expect(text()).toContain("Windows was blocking Tellwright from your mic");
  });

  it("says a write error stopped this meeting, and not another one", async () => {
    await open();
    await emit({ type: "RecordingFailed", id: 4, reason: "no storage space" });
    expect(text()).not.toContain("couldn't save this meeting's audio");
    await emit({ type: "RecordingFailed", id: 3, reason: "no storage space" });
    await flush();
    expect(text()).toContain("Tellwright couldn't save this meeting's audio (no storage space)");
  });
});

describe("the timeline reads the transcript from where it is asked (One line)", () => {
  it("opens the Transcript tab and focuses that line", async () => {
    h.segments = [
      { label: "a", start_ms: 1_000, end_ms: 2_000, text: "first line" },
      { label: "b", start_ms: 600_000, end_ms: 601_000, text: "second line" },
    ];
    await open();
    // The timeline is part of the Transcript tab.
    await act(async () => tab("Transcript").click());
    const slider = host.querySelector('[role="slider"]')!;
    for (const k of ["ArrowRight", "Enter"])
      await act(async () => {
        slider.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true }));
      });
    expect(document.activeElement?.textContent).toContain("second line");
  });
});

describe("MeetingView summary order", () => {
  it("shows the decisions, the tasks and the moments, and keeps the rest closed under All details", async () => {
    h.summary = [
      "## Overview",
      "The launch moves.",
      "## Payments",
      "- The retry fires twice.",
      "## Important moments",
      "- [04:10] The freeze was announced.",
      "## Decisions",
      "- Launch on March 3rd",
      "## Tasks",
      "- Mei: fix the retry (Thursday)",
    ].join("\n");
    await open();
    const shown = host.querySelector(".meeting-art")!.textContent!;
    const at = ["The launch moves.", "Launch on March 3rd", "fix the retry", "The freeze was announced.", "The retry fires twice."].map((s) => shown.indexOf(s));
    expect(at.every((i) => i >= 0)).toBe(true);
    expect([...at].sort((a, b) => a - b)).toEqual(at);
    const details = host.querySelector<HTMLDetailsElement>("details.meeting-details")!;
    expect(details.open).toBe(false);
    expect(details.querySelector("summary")!.textContent).toBe("All details");
    expect(details.textContent).toContain("The retry fires twice.");
    expect(details.textContent).not.toContain("Launch on March 3rd");
  });
});
