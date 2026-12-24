// @vitest-environment happy-dom
// The notepad beside the call says what the live meeting records (Verification B H1, M-1, M-2, M3,
// F4): the browser it records (all tabs), everything but Whisper, an unknown source, no mic, and a
// call that went silent, whether told live or kept by the core.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  capture: "browser" as string,
  app: "Edge" as string | null,
  echo: true,
  mic: true,
  silent: false,
  gaps: [] as { lost_ms: number; back_ms: number | null }[],
  blocked: false,
  micSilent: false,
  micName: null as string | null,
  micFallback: false,
  notes: { state: "Ready" } as unknown,
  onMeeting: [] as ((e: { payload: unknown }) => void)[],
  saves: [] as [number, string][],
  stopFails: 0,
  liveId: 9,
  saveFails: false,
}));

vi.mock("@/bindings", () => ({
  commands: {},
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
const sound = vi.hoisted(() => ({ level: null as null | ((e: { payload: number }) => void) }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, fn: (e: { payload: number }) => void) => {
    if (name === "meeting-level") sound.level = fn;
    return () => {};
  },
}));
vi.mock("@/ipc", () => {
  const ok = (data: unknown) => Promise.resolve({ status: "ok", data });
  const row = {
    id: 9,
    started_at: "2026-11-29T09:00:00Z",
    ended_at: null,
    platform: "meet",
    title: "",
    status: "recording",
  };
  return {
    ipc: {
      meeting: {
        meetingList: () => ok([{ ...row, id: h.liveId }]),
        meetingGet: () =>
          ok({
            meeting: row,
            speakers: [],
            flags: [],
            segments: [],
            notes: "",
            transcript: "",
            summary: "",
            dropped_frames: 0,
            capture: h.capture,
            capture_app: h.app,
            echo_cancelled: h.echo,
            mic_recorded: h.mic,
            call_silent: h.silent,
            mic_gaps: h.gaps,
            mic_blocked: h.blocked,
            mic_silent: h.micSilent,
            mic_name: h.micName,
            mic_fallback: h.micFallback,
          }),
        meetingNotesSave: (id: number, notes: string) => {
          h.saves.push([id, notes]);
          return h.saveFails ? Promise.resolve({ status: "error", error: "disk full" }) : ok(null);
        },
        meetingFlag: () => ok(0),
        meetingStop: () =>
          h.stopFails-- > 0 ? Promise.resolve({ status: "error", error: "stop failed" }) : ok(9),
      },
      settings: {
        modelsInfo: () => ok({ meeting_model: { model: "e4b.gguf", status: h.notes } }),
      },
    },
  };
});

import { Notepad } from "./Notepad";

let root: Root;
let host: HTMLElement;
const text = () => host.textContent ?? "";

beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({ lng: "en", resources: { en: { translation: en } } });
});

beforeEach(() => {
  Object.assign(h, {
    capture: "browser",
    app: "Edge",
    echo: true,
    mic: true,
    silent: false,
    gaps: [],
    blocked: false,
    micSilent: false,
    micName: null,
    micFallback: false,
    notes: { state: "Ready" },
    onMeeting: [],
    saves: [],
    stopFails: 0,
    liveId: 9,
    saveFails: false,
  });
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

const open = async () => {
  await act(async () => root.render(<Notepad />));
  await act(async () => {});
};

describe("Notepad says what the live meeting records (F4)", () => {
  it("names the browser it records, all tabs, with no warning", async () => {
    await open();
    expect(text()).toContain("Recording call audio from Edge (all tabs)");
    expect(host.querySelector(".bg-w-amber-tint")).toBeNull();
  });

  it("warns for everything but Tellwright", async () => {
    h.capture = "all_but_whisper";
    h.app = null;
    await open();
    expect(text()).toContain("records all the sound on your PC except Tellwright");
  });

  it("warns when the source isn't known (M-1)", async () => {
    h.capture = "none";
    h.app = null;
    await open();
    expect(text()).toContain("can't tell what this meeting is recording");
  });

  it("says the user's voice isn't recorded without a mic (M3)", async () => {
    h.mic = false;
    h.echo = false;
    await open();
    expect(text()).toContain("Your mic isn't being recorded");
    expect(text()).not.toContain("no echo cancellation");
  });

  it("says the call went silent, told live or kept by the core (M-2)", async () => {
    await open();
    expect(text()).not.toContain("hasn't heard the call");
    await act(async () => h.onMeeting.forEach((fn) => fn({ payload: { type: "CallSilent", id: 8 } })));
    expect(text()).not.toContain("hasn't heard the call");
    await act(async () => h.onMeeting.forEach((fn) => fn({ payload: { type: "CallSilent", id: 9 } })));
    expect(text()).toContain("Tellwright hasn't heard the call for a while. If the others' audio stopped, check the call's browser tab.");

    act(() => root.unmount());
    root = createRoot(host);
    h.silent = true;
    await open();
    expect(text()).toContain("Tellwright hasn't heard the call for a while. If the others' audio stopped, check the call's browser tab.");
  });

  it("says the mic was lost while the call still records, told live or kept by the core (vc-hunt-H1)", async () => {
    await open();
    expect(text()).not.toContain("Tellwright lost your mic");
    await act(async () => h.onMeeting.forEach((fn) => fn({ payload: { type: "MicLost", id: 8, at_ms: 65_000 } })));
    expect(text()).not.toContain("Tellwright lost your mic");
    await act(async () => h.onMeeting.forEach((fn) => fn({ payload: { type: "MicLost", id: 9, at_ms: 65_000 } })));
    expect(text()).toContain("Tellwright lost your mic at 1:05");
    expect(text()).toContain("The call is still recorded.");

    act(() => root.unmount());
    root = createRoot(host);
    h.gaps = [{ lost_ms: 65_000, back_ms: null }];
    await open();
    expect(text()).toContain("Tellwright lost your mic at 1:05");
  });

  it("says when the mic came back, and the stretch it missed (vc-hunt-H1)", async () => {
    await open();
    await act(async () => h.onMeeting.forEach((fn) => fn({ payload: { type: "MicLost", id: 9, at_ms: 65_000 } })));
    await act(async () => h.onMeeting.forEach((fn) => fn({ payload: { type: "MicBack", id: 9, at_ms: 90_000 } })));
    expect(text()).not.toContain("Tellwright lost your mic");
    expect(text()).toContain("Your mic wasn't recorded from 1:05 to 1:30.");
  });

  it("says which mic records after it came back, and its echo state (vc-mrec-M2)", async () => {
    await open();
    expect(text()).not.toContain("no echo cancellation");
    await act(async () => h.onMeeting.forEach((fn) => fn({ payload: { type: "MicLost", id: 9, at_ms: 65_000 } })));
    await act(async () =>
      h.onMeeting.forEach((fn) =>
        fn({ payload: { type: "MicBack", id: 9, at_ms: 90_000, mic_name: "Laptop Microphone", echo_cancelled: false } }),
      ),
    );
    expect(text()).toContain("Your mic is back from 1:30, recording with Laptop Microphone.");
    expect(text()).toContain("no echo cancellation");
  });

  it("never names the old mic when the mic back has no name (vc-mrec-M2-L1)", async () => {
    h.micName = "Jabra Headset";
    await open();
    await act(async () => h.onMeeting.forEach((fn) => fn({ payload: { type: "MicLost", id: 9, at_ms: 65_000 } })));
    await act(async () =>
      h.onMeeting.forEach((fn) =>
        fn({ payload: { type: "MicBack", id: 9, at_ms: 90_000, mic_name: null, echo_cancelled: true } }),
      ),
    );
    expect(text()).toContain("Your mic wasn't recorded from 1:05 to 1:30.");
    expect(text()).not.toContain("Jabra Headset");
  });

  it("drops the stand-in line once a mic is back (PR-1)", async () => {
    h.micName = "Desk Microphone";
    h.micFallback = true;
    await open();
    expect(text()).toContain("The mic picked in Settings wasn't connected");
    await act(async () => h.onMeeting.forEach((fn) => fn({ payload: { type: "MicLost", id: 9, at_ms: 65_000 } })));
    await act(async () =>
      h.onMeeting.forEach((fn) =>
        fn({ payload: { type: "MicBack", id: 9, at_ms: 90_000, mic_name: "Jabra Headset", echo_cancelled: true } }),
      ),
    );
    expect(text()).not.toContain("wasn't connected");
    expect(text()).toContain("recording with Jabra Headset.");
  });

  it("says Windows blocks the mic, not only that it isn't recorded (vc-hunt-M8)", async () => {
    h.mic = false;
    h.echo = false;
    h.blocked = true;
    await open();
    expect(text()).toContain("Windows is blocking Tellwright from your mic");
    expect(text()).not.toContain("Your mic isn't being recorded");
  });

  it("says the mic sends only silence, told live or kept by the core (vc-hunt-M8)", async () => {
    await open();
    expect(text()).not.toContain("only silence");
    await act(async () => h.onMeeting.forEach((fn) => fn({ payload: { type: "MicSilent", id: 8 } })));
    expect(text()).not.toContain("only silence");
    await act(async () => h.onMeeting.forEach((fn) => fn({ payload: { type: "MicSilent", id: 9 } })));
    expect(text()).toContain("Your mic is sending only silence");
    // PR-3: the mic picker is on the General page; no page is named Settings.
    expect(text()).toContain("choose another mic on the General page.");
    // vb-mrec-M1: sound again ends it, for the live meeting only.
    await act(async () => h.onMeeting.forEach((fn) => fn({ payload: { type: "MicHeard", id: 8 } })));
    expect(text()).toContain("only silence");
    await act(async () => h.onMeeting.forEach((fn) => fn({ payload: { type: "MicHeard", id: 9 } })));
    expect(text()).not.toContain("only silence");

    act(() => root.unmount());
    root = createRoot(host);
    h.micSilent = true;
    await open();
    expect(text()).toContain("Your mic is sending only silence");
  });

  it("says a recording a write error stopped was ended, with the error's kind only (vc-hunt-M4)", async () => {
    await open();
    const failed = (id: number) => ({ payload: { type: "RecordingFailed", id, reason: "no storage space" } });
    await act(async () => h.onMeeting.forEach((fn) => fn(failed(8))));
    expect(text()).not.toContain("couldn't save this meeting's audio");
    await act(async () => h.onMeeting.forEach((fn) => fn(failed(9))));
    expect(text()).toContain("Tellwright couldn't save this meeting's audio (no storage space), so the meeting was stopped.");
    expect(text()).toContain("What it recorded until then is kept.");
  });
});

// t6 Task 16 (SM-UI): the meeting HUD says "Preparing the notes model…" until the meeting model is
// ready, and the rule-10 message when it didn't load.
describe("Notepad says how the notes model is doing", () => {
  const tell = (status: unknown) =>
    act(async () => h.onMeeting.forEach((fn) => fn({ payload: { type: "NotesModel", status } })));

  it("says it is preparing, read at open or told live, until it is ready", async () => {
    h.notes = { state: "Loading" };
    await open();
    expect(text()).toContain("Preparing the notes model…");
    await tell({ state: "Ready" });
    expect(text()).not.toContain("Preparing the notes model…");
    await tell({ state: "Loading" });
    expect(text()).toContain("Preparing the notes model…");
  });

  it("says nothing while it is ready", async () => {
    await open();
    expect(text()).not.toContain("notes model");
  });

  it("says the meeting still records when it didn't load (rule 10)", async () => {
    await open();
    await tell({ state: "Failed", reason: "not enough free RAM" });
    expect(text()).toContain("The notes model didn't load");
    expect(text()).toContain("The meeting still records");
    expect(text()).not.toContain("Preparing the notes model…");
  });
});

// Decision 103 (second addendum): notes typed just before a stop reach the summary. The notepad
// debounces typing by 1 s; a stop from the keybind or the Meetings tab tells it Stopped, and it saves
// what is pending to that meeting at once, inside the core's NOTES_GRACE, instead of a second later.
describe("Notepad saves what was typed just before a stop", () => {
  const type = (value: string) =>
    act(async () => {
      const area = host.querySelector("textarea")!;
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(area, value);
      area.dispatchEvent(new Event("input", { bubbles: true }));
    });

  it("saves notes typed 0.5 s before a keybind stop on Stopped, to that meeting, before the debounce", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: false, toFake: ["setTimeout", "clearTimeout"] });
    try {
      await open();
      await type("1. budget\n2. the last words");
      await act(async () => void vi.advanceTimersByTime(500));
      expect(h.saves).toEqual([]);
      await act(async () => h.onMeeting.forEach((fn) => fn({ payload: { type: "Stopped", id: 9 } })));
      expect(h.saves).toEqual([[9, "1. budget\n2. the last words"]]);
    } finally {
      vi.useRealTimers();
    }
  });
});

// t7-vf-09: the old meeting's saver still flushes once the next meeting is on screen.
describe("Notepad keeps a meeting's failed save out of the next meeting (t7-vf-09)", () => {
  it("says nothing in the next meeting's footer when the old meeting's closing save fails", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: false, toFake: ["setTimeout", "clearTimeout"] });
    try {
      await open();
      await act(async () => {
        const area = host.querySelector("textarea")!;
        Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(area, "old words");
        area.dispatchEvent(new Event("input", { bubbles: true }));
      });
      h.saveFails = true;
      h.liveId = 10;
      await act(async () => h.onMeeting.forEach((fn) => fn({ payload: { type: "Started", id: 10 } })));
      await act(async () => {});
      expect(h.saves).toEqual([
        [9, "old words"],
        [9, "old words"],
      ]);
      expect(host.querySelector("footer [role=status]")!.textContent).toBe("");
    } finally {
      vi.useRealTimers();
    }
  });

  it("t7-vf-26: the old meeting's last words are retried after the meeting moved on, and land", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: false, toFake: ["setTimeout", "clearTimeout"] });
    try {
      await open();
      await act(async () => {
        const area = host.querySelector("textarea")!;
        Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(area, "old words");
        area.dispatchEvent(new Event("input", { bubbles: true }));
      });
      h.saveFails = true;
      h.liveId = 10;
      await act(async () => h.onMeeting.forEach((fn) => fn({ payload: { type: "Started", id: 10 } })));
      await act(async () => {});
      expect(h.saves).toHaveLength(2);
      // The disk is back inside the 10 s grace: the next try lands, for meeting 9, not 10.
      h.saveFails = false;
      await act(async () => void vi.advanceTimersByTime(10_000));
      await act(async () => {});
      expect(h.saves).toEqual([
        [9, "old words"],
        [9, "old words"],
        [9, "old words"],
      ]);
    } finally {
      vi.useRealTimers();
    }
  });
});

const stopButton = () =>
  [...host.querySelectorAll("button")].find((b) => /Stop/.test(b.textContent ?? ""))!;
const press = () => act(async () => stopButton().click());

// cl-audit-MT3: a failed stop's "Couldn't stop the meeting" goes once a stop works; it isn't left on
// the screen after the meeting ended.
describe("Notepad clears a failed stop's error once a stop works (cl-audit-MT3)", () => {
  it("shows the error after a failed stop and drops it after a stop that works", async () => {
    h.stopFails = 1;
    await open();
    await press();
    await press();
    await act(async () => {});
    expect(text()).toContain(en.meetings.errors.stop);
    await press();
    await press();
    await act(async () => {});
    expect(text()).not.toContain(en.meetings.errors.stop);
  });
});

// cl-audit-MT4: the first Stop press asks for a second one; that ask is announced (a polite status),
// and the announcement goes when the ask lapses after 3 s.
describe("Notepad announces the Stop confirm (cl-audit-MT4)", () => {
  const status = () =>
    [...host.querySelectorAll('[role="status"]')].map((s) => s.textContent ?? "").join(" | ");

  it("says to press Stop again, and stops saying it when the ask lapses", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: false, toFake: ["setTimeout", "clearTimeout", "setInterval", "clearInterval"] });
    try {
      await open();
      expect(status()).not.toContain(en.meetings.notepad.stopConfirmHint);
      await press();
      expect(status()).toContain(en.meetings.notepad.stopConfirmHint);
      await act(async () => void vi.advanceTimersByTime(3000));
      expect(status()).not.toContain(en.meetings.notepad.stopConfirmHint);
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("the notepad's line (One line)", () => {
  it("listens only while sound levels arrive", async () => {
    await open();
    const state = () => host.querySelector("[data-state]")!.getAttribute("data-state");
    expect(state()).toBe("idle");
    await act(async () => sound.level!({ payload: 0.04 }));
    expect(state()).toBe("listening");
  });

  it("ticks each flag, and never moves without a sound level", async () => {
    await open();
    expect(host.querySelectorAll('[data-part="tick"]')).toHaveLength(0);
    await act(async () => h.onMeeting.forEach((fn) => fn({ payload: { type: "Flagged", at_ms: 1_000 } })));
    expect(host.querySelectorAll('[data-part="tick"]')).toHaveLength(1);
    expect(host.textContent).toContain(en.meetings.notepad.flagged.replace("{{time}}", "0:01"));
  });
});
