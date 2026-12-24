// @vitest-environment happy-dom
// d264 zoom-5 (CL 1.1, the keyboard twin of the card): while the core has a call detected and no meeting is live,
// Meetings offers "Record this Zoom meeting" beside Start; it calls the card's Record command by the app's id and
// goes when the call ends. A core without call detection shows nothing.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  detected: null as { id: string; display: string } | null,
  broken: false,
  calls: [] as unknown[][],
  gate: null as Promise<void> | null,
  listeners: [] as ((e: { payload: unknown }) => void)[],
}));

vi.mock("@/bindings", () => ({
  commands: {},
  events: {
    meeting: {
      listen: async (cb: (e: { payload: unknown }) => void) => {
        h.listeners.push(cb);
        return () => void (h.listeners = h.listeners.filter((l) => l !== cb));
      },
    },
  },
}));
vi.mock("@tauri-apps/plugin-os", () => ({ platform: () => "windows" }));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: async (name: string, args?: unknown) => {
    h.calls.push([name, args]);
    if (h.broken) throw "command call_detected_get not found";
    if (name === "call_detected_get") {
      const answer = h.detected;
      if (h.gate) await h.gate;
      return answer;
    }
    if (name === "call_record") return 7;
    return null;
  },
}));
vi.mock("@/ipc", () => {
  const ok = (data: unknown) => Promise.resolve({ status: "ok", data });
  return { ipc: { meeting: { meetingList: () => ok([]), meetingStart: () => ok(1), meetingStop: () => ok(1) } } };
});
vi.mock("../meetings/MeetingView", () => ({ MeetingView: ({ id }: { id: number }) => <p data-meeting-view={id} /> }));
vi.mock("../meetings/MeetingSettings", () => ({ MeetingSettings: () => null }));

import { MeetingsRoute } from "./meetings";

let root: Root;
let host: HTMLElement;
const flush = () => act(async () => {});
const target = () => host.querySelector<HTMLButtonElement>('[data-testid="record-detected-call"]');

beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({ lng: "en", resources: { en: { translation: en } } });
});
beforeEach(() => {
  vi.useFakeTimers();
  h.detected = null;
  h.broken = false;
  h.calls = [];
  h.listeners = [];
  h.gate = null;
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.useRealTimers();
});
const mount = async () => {
  act(() => root.render(<MeetingsRoute />));
  await flush();
  await flush();
};

test("no detected call: no target", async () => {
  await mount();
  expect(target()).toBeNull();
});

test("a detected Zoom call is offered by its fixed name, and Record calls the card's command by id", async () => {
  h.detected = { id: "zoom", display: "Zoom" };
  await mount();
  expect(target()?.textContent?.replace(/[⁨⁩]/g, "")).toBe("Record this Zoom meeting");
  await act(async () => target()!.click());
  await flush();
  expect(h.calls).toContainEqual(["call_record", { id: "zoom" }]);
});

const fire = (payload: object) => act(async () => void h.listeners.forEach((l) => l({ payload })));
const detectCalls = () => h.calls.filter((c) => c[0] === "call_detected_get").length;

test("the target follows the core's CallDetectionChanged events: it goes when the call ends and comes back when one starts", async () => {
  h.detected = { id: "zoom", display: "Zoom" };
  await mount();
  expect(target()).not.toBeNull();
  await fire({ type: "CallDetectionChanged", app: null });
  expect(target()).toBeNull();
  await fire({ type: "CallDetectionChanged", app: { id: "zoom", display: "Zoom" } });
  expect(target()?.textContent?.replace(/[⁨⁩]/g, "")).toBe("Record this Zoom meeting");
});

test("a read still in flight when the call-ended event arrives does not bring the old call back", async () => {
  let release!: () => void;
  h.gate = new Promise<void>((r) => (release = r));
  h.detected = { id: "zoom", display: "Zoom" };
  await mount();
  expect(target()).toBeNull();
  await fire({ type: "CallDetectionChanged", app: null });
  release();
  await flush();
  expect(target()).toBeNull();
});

test("a read still in flight when a call-started event arrives does not clear it", async () => {
  let release!: () => void;
  h.gate = new Promise<void>((r) => (release = r));
  h.detected = null;
  await mount();
  await fire({ type: "CallDetectionChanged", app: { id: "zoom", display: "Zoom" } });
  release();
  await flush();
  expect(target()).not.toBeNull();
});

test("nothing polls: the detected call is read once, then only the events say", async () => {
  h.detected = { id: "zoom", display: "Zoom" };
  await mount();
  expect(detectCalls()).toBe(1);
  await act(async () => void vi.advanceTimersByTime(60_000));
  await flush();
  expect(detectCalls()).toBe(1);
});

test("an event with no usable app name changes nothing but clears the target", async () => {
  h.detected = { id: "zoom", display: "Zoom" };
  await mount();
  await fire({ type: "CallDetectionChanged", app: { id: "zoom", display: "" } });
  expect(target()).toBeNull();
  await fire({ type: "SomethingElse" });
  expect(target()).toBeNull();
});

test("a core with no call detection shows nothing and raises no error", async () => {
  h.broken = true;
  await mount();
  expect(target()).toBeNull();
  expect(host.querySelector('[role="alert"]')).toBeNull();
});
