// @vitest-environment happy-dom
// The work-mode card is never silent (flow F2, orchestrator): after "Turn on" it says it is turning
// on, and if the command fails, never answers, or nothing comes of it in 5 s, it says so and offers
// the button again.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

type Result = { status: "ok"; data: null } | { status: "error"; error: string };
const OK: Result = { status: "ok", data: null };

const h = vi.hoisted(() => ({
  fire: null as ((e: { payload: unknown }) => void) | null,
  answers: [] as boolean[],
  /** What the next answer_work_prompt does. */
  reply: null as null | (() => Promise<unknown>),
}));

vi.mock("./events", () => ({
  events: {
    overlay: {
      listen: (cb: (e: { payload: unknown }) => void) => {
        h.fire = cb;
        return Promise.resolve(() => {});
      },
    },
  },
  overlayCommands: new Proxy(
    {},
    {
      get: (_t, name: string) => (yes: boolean) => {
        if (name !== "answerWorkPrompt") return Promise.resolve({ status: "ok", data: null });
        h.answers.push(yes);
        return h.reply!();
      },
    },
  ),
  OVERLAY_RECTS_EVENT: "overlay-rects",
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: () => Promise.resolve(() => {}),
  emit: () => Promise.resolve(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: async () => null }));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: () => Promise.resolve() }));
vi.mock("@/ipc", () => ({
  ipc: { settings: { getKeybinds: () => Promise.resolve({ status: "ok", data: [] }) } },
}));

import Overlay from "./Overlay";

const TURNING_ON = en.meetings.workMode.turningOn;
const FAILED = en.firstrun.done.tryFailed;

let host: HTMLDivElement;
let root: Root | null = null;
beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({
    resources: { en: { translation: en } },
    lng: "en",
    interpolation: { escapeValue: false },
    react: { useSuspense: false },
  });
});
beforeEach(async () => {
  vi.useFakeTimers();
  h.answers = [];
  h.reply = () => Promise.resolve(OK);
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  await act(async () => root!.render(<Overlay />));
  await fire({ type: "WorkPrompt", feature: "dictation" });
});
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  host.remove();
  vi.useRealTimers();
});

const pass = async (ms: number) => act(async () => void (await vi.advanceTimersByTimeAsync(ms)));
const fire = async (...payloads: unknown[]) => {
  await act(async () => {
    for (const payload of payloads) h.fire!({ payload });
  });
  await pass(0);
};
const button = (name: string) => [...host.querySelectorAll("button")].find((b) => b.textContent === name);
const turnOn = () => button(en.overlay.activate);
const press = async (el: HTMLElement) => {
  await act(async () => el.click());
  await pass(0);
};
const enter = async () => {
  await act(async () => {
    document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
  });
  await pass(0);
};
/** The card's own words, not the screen reader's line. */
const card = () => host.querySelector(".wo-card")?.textContent ?? "";
const said = () => host.querySelector('[role="status"]')?.textContent ?? "";
const offeredAgain = () => turnOn()?.disabled === false;

test.each([
  ["a click", () => press(turnOn()!)],
  ["Enter", enter],
])("%s sends the answer and the card says it is turning on", async (_how, answer) => {
  await answer();
  expect(h.answers).toEqual([true]);
  expect(card()).toContain(TURNING_ON);
  expect(said()).toBe(TURNING_ON);
  expect(offeredAgain()).toBe(false);
});

test("a second Enter while it is turning on sends nothing more", async () => {
  await enter();
  await enter();
  expect(h.answers).toEqual([true]);
});

test.each([
  ["an error answer", () => Promise.resolve<Result>({ status: "error", error: "no" })],
  ["a rejected call", () => Promise.reject(new Error("ipc"))],
])("%s: the card says it didn't turn on and offers the button again", async (_what, reply) => {
  h.reply = reply;
  await press(turnOn()!);
  expect(card()).toContain(FAILED);
  expect(said()).toBe(FAILED);
  expect(offeredAgain()).toBe(true);
  h.reply = () => Promise.resolve(OK);
  await press(turnOn()!);
  expect(h.answers).toEqual([true, true]);
  expect(card()).toContain(TURNING_ON);
});

test.each([
  ["no answer at all", () => new Promise<Result>(() => {})],
  ["an ok answer that changes nothing", () => Promise.resolve(OK)],
])("%s: after 5 s the card says it didn't turn on and offers the button again", async (_what, reply) => {
  h.reply = reply;
  await press(turnOn()!);
  await pass(4900);
  expect(card()).toContain(TURNING_ON);
  await pass(200);
  expect(card()).toContain(FAILED);
  expect(offeredAgain()).toBe(true);
});

test("once the take starts nothing more is said, and a later prompt starts clean", async () => {
  await press(turnOn()!);
  await fire({ type: "Show", placement: "centered" });
  await pass(10_000);
  expect(host.textContent).not.toContain(FAILED);
  await fire({ type: "Hide" }, { type: "WorkPrompt", feature: "dictation" });
  expect(card()).not.toContain(TURNING_ON);
  expect(offeredAgain()).toBe(true);
});

test("a new prompt over a stuck one starts clean", async () => {
  h.reply = () => new Promise<Result>(() => {});
  await press(turnOn()!);
  await fire({ type: "WorkPrompt", feature: "dictation" });
  expect(card()).not.toContain(TURNING_ON);
  expect(offeredAgain()).toBe(true);
});

test("Not now still says no", async () => {
  await press(button(en.overlay.notNow)!);
  expect(h.answers).toEqual([false]);
});
