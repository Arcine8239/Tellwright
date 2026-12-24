// @vitest-environment happy-dom
// The Meetings tab's notes field in a real DOM (t7-vf-10b): it must never save stale text over the
// notepad's last words. (When the notes are final is MeetingView's call: MeetingView.dom.test.tsx.)
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({ saved: [] as { id: number; text: string }[], fail: false }));

vi.mock("@/bindings", () => ({ commands: {} }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@/ipc", () => ({
  ipc: {
    meeting: {
      meetingNotesSet: async (id: number, text: string) => {
        if (h.fail) return { status: "error", error: "disk full" };
        h.saved.push({ id, text });
        return { status: "ok", data: null };
      },
    },
  },
}));

import { Notes } from "./MeetingView";

const ENDED = "2026-11-29T09:45:00Z";
const at = (ms: number) => new Date(Date.parse(ENDED) + ms);

let root: Root;
let host: HTMLElement;
const textbox = () => host.querySelector("textarea");
const typeInto = (value: string) =>
  act(() => {
    const area = textbox()!;
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(area, value);
    area.dispatchEvent(new Event("input", { bubbles: true }));
  });

beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({ lng: "en", resources: { en: { translation: en } } });
});

beforeEach(() => {
  vi.useFakeTimers();
  h.saved.length = 0;
  h.fail = false;
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.useRealTimers();
});

const render = (props: Partial<Parameters<typeof Notes>[0]> = {}) =>
  act(() =>
    root.render(
      <Notes id={3} notes="1. budget" editable {...props} />,
    ),
  );

describe("Notes (t7-vf-10b)", () => {
  it("takes the core's newer notes when the meeting is reloaded, instead of keeping the text it opened with", () => {
    vi.setSystemTime(at(60_000));
    render({ editable: false });
    // processing -> ready: the view reloads, and the notes now hold the notepad's last words.
    render({ notes: "1. budget\n2. last words" });
    expect(textbox()?.value).toBe("1. budget\n2. last words");
  });

  it("is read-only when the view says the notes aren't final", () => {
    vi.setSystemTime(at(2_000));
    render({ editable: false });
    expect(textbox()).toBeNull();
  });

  it("t7-vf-34: keeps what you typed when the core's notes change underneath", async () => {
    vi.setSystemTime(at(60_000));
    render();
    typeInto("1. budget\n2. mine");
    render({ notes: "1. budget\n2. theirs" });
    expect(textbox()?.value).toBe("1. budget\n2. mine");
    await act(async () => void (await vi.advanceTimersByTimeAsync(1000)));
    expect(h.saved).toEqual([{ id: 3, text: "1. budget\n2. mine" }]);
  });

  it("t7-vf-32: typing back to the old text and then taking newer notes drops the pending save", async () => {
    vi.setSystemTime(at(60_000));
    render();
    typeInto("1. budget\n2. oops");
    typeInto("1. budget"); // back to what the field was based on: counts as not typed
    render({ notes: "1. budget\n2. from the notepad" });
    expect(textbox()?.value).toBe("1. budget\n2. from the notepad");
    await act(async () => void (await vi.advanceTimersByTimeAsync(5000)));
    expect(h.saved).toEqual([]);
  });

  it("t7-vf-33: says why the notes are read-only for a moment, and says when they open", () => {
    vi.setSystemTime(at(2_000));
    render({ editable: false, waiting: true, notes: "" });
    expect(host.textContent).toContain("Your notes open for editing in a moment.");
    expect(host.textContent).not.toContain("You didn't take notes");
    expect(host.querySelector('[role="status"]')).not.toBeNull();
    render({ editable: true, waiting: false, notes: "" });
    expect(textbox()).not.toBeNull();
    expect(host.querySelector('[role="status"]')?.textContent).toBe("You can edit your notes now.");
  });

  it("t7-vf-26: leaving the tab while the disk fails still lands the last words on a retry", async () => {
    vi.setSystemTime(at(60_000));
    render();
    act(() => {
      const area = textbox()!;
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(area, "1. budget\n2. last words");
      area.dispatchEvent(new Event("input", { bubbles: true }));
    });
    h.fail = true;
    await act(async () => root.render(null));
    expect(h.saved).toEqual([]);
    h.fail = false;
    await act(async () => void (await vi.advanceTimersByTimeAsync(4000)));
    expect(h.saved).toEqual([{ id: 3, text: "1. budget\n2. last words" }]);
  });

  it("is editable at once for a meeting that ended long ago", () => {
    vi.setSystemTime(at(60_000));
    render();
    expect(textbox()?.value).toBe("1. budget");
  });
});
