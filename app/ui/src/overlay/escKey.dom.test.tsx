// @vitest-environment happy-dom
// vb-d192-M1: when the hook has fallen back the overlay has the keyboard, and its own Escape used to
// call cancel, so one stray Esc dropped a long take. While a take is up (listening, rewriting, or a
// draft not being fixed) Escape now goes to the core as overlay_esc (Input::Esc), which decides:
// a short take cancels, a long one asks for a second Esc. Everywhere else Escape is as it was: the
// error card closes, a notice and the work-mode prompt cancel, the agent's Shift+Esc stops all and
// its Esc cancels, a comment keeps today's handling, and a draft fix keeps its own. In the context
// state Escape is the core's too (vb-d192-M2): Input::Esc there keeps the words as dictation, where
// cancel would drop the whole take.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  fire: null as ((e: { payload: unknown }) => void) | null,
  /** Overlay commands called, by name. */
  commands: [] as string[],
  /** Tauri commands invoked by name (the bindings' own, such as agent_overlay_stop_all). */
  invoked: [] as string[],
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
      get: (_t, name: string) => async () => {
        h.commands.push(name);
        return { status: "ok", data: null };
      },
    },
  ),
  OVERLAY_RECTS_EVENT: "overlay-rects",
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: () => Promise.resolve(() => {}),
  emit: () => Promise.resolve(),
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: async (name: string) => {
    h.invoked.push(name);
    return null;
  },
}));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: () => Promise.resolve() }));
vi.mock("@/ipc", () => ({
  ipc: { settings: { getKeybinds: () => Promise.resolve({ status: "ok", data: [] }) } },
}));

import Overlay from "./Overlay";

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
  h.commands = [];
  h.invoked = [];
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  await act(async () => root!.render(<Overlay />));
});
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  host.remove();
});

const flush = async () => {
  for (let i = 0; i < 5; i++) await act(async () => {});
};
const fire = async (...payloads: unknown[]) => {
  act(() => {
    for (const payload of payloads) h.fire!({ payload });
  });
  await flush();
};
const key = async (el: HTMLElement | Document, k: string, shift = false) => {
  await act(async () => {
    el.dispatchEvent(new KeyboardEvent("keydown", { key: k, shiftKey: shift, bubbles: true, cancelable: true }));
  });
  await flush();
};
const esc = (shift = false) => key(document.body, "Escape", shift);

const SHOW = { type: "Show", placement: "centered" };
const LIVE = { type: "Live", done: "so the plan for Thursday is", partial: "that we" };
const DRAFT = [{ type: "DraftChunk", text: "The plan for Thursday is that we meet." }, { type: "DraftDone", missing: [] }];
const box = () => host.querySelector<HTMLTextAreaElement>("textarea[data-testid=overlay-draft]")!;

test("a short take: Escape goes to the core (overlay_esc), which decides; the overlay never cancels it", async () => {
  await fire(SHOW, LIVE);
  await esc();
  expect(h.commands).toEqual(["overlayEsc"]);
});

test("a long take asking for a second Esc: Escape goes to the core again, never straight to cancel", async () => {
  await fire(SHOW, LIVE, { type: "EscPending", on: true });
  await esc();
  expect(h.commands).toEqual(["overlayEsc"]);
});

test("rewriting and the draft (not being fixed): Escape goes to the core", async () => {
  await fire(SHOW, LIVE, { type: "Loading" });
  await esc();
  expect(h.commands).toEqual(["overlayEsc"]);
  h.commands = [];
  await fire(DRAFT[0]);
  await esc();
  expect(h.commands).toEqual(["overlayEsc"]);
  h.commands = [];
  await fire(DRAFT[1]);
  await esc();
  expect(h.commands).toEqual(["overlayEsc"]);
});

test("while the draft is being fixed Escape keeps today's handling, never overlay_esc", async () => {
  await fire(SHOW, ...DRAFT);
  // Esc in the box undoes the fix and gives the keys back (vc-t10-4-M1).
  const set = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
  act(() => {
    box().focus();
    set.call(box(), "The plan for Friday is that we meet.");
    box().dispatchEvent(new Event("input", { bubbles: true }));
  });
  await flush();
  await key(box(), "Escape");
  expect(h.commands).toEqual(["startDraftEdit", "endDraftEdit"]);
  // A fix kept with the focus gone: the core has let Esc go, so the overlay's Escape discards (today's).
  h.commands = [];
  act(() => {
    box().focus();
    set.call(box(), "The plan for Friday is that we meet.");
    box().dispatchEvent(new Event("input", { bubbles: true }));
  });
  act(() => box().blur());
  await flush();
  await esc();
  expect(h.commands).not.toContain("overlayEsc");
  expect(h.commands).toContain("cancel");
});

test("the error card: Escape closes it (cancel), never overlay_esc", async () => {
  await fire(SHOW, LIVE, { type: "Error", message: "mic_silent: only silence" });
  expect(host.querySelector("[role=alert]")).not.toBeNull();
  await esc();
  expect(h.commands).toEqual(["cancel"]);
  expect(host.querySelector("[role=alert]")).toBeNull();
});

test("a notice: Escape cancels, as it did", async () => {
  await fire(SHOW, { type: "Inserted", via: "clipboard" });
  await esc();
  expect(h.commands).toEqual(["cancel"]);
  h.commands = [];
  await fire(SHOW, { type: "Learned", id: 7, text: "Oriven", heard: "Orivan", active: false, ask_after_paste: false });
  await esc();
  expect(h.commands).toEqual(["cancel"]);
});

test("the work-mode prompt: Escape cancels, as it did", async () => {
  await fire({ type: "WorkPrompt", feature: "dictation" });
  await esc();
  expect(h.commands).toEqual(["cancel"]);
});

test("vb-d192-M2: in the context state Escape goes to the core, which keeps the words", async () => {
  await fire(SHOW, LIVE, { type: "ContextStart" });
  await esc();
  expect(h.commands).toEqual(["overlayEsc"]);
  expect(h.commands).not.toContain("cancel");
});

test("a comment keeps today's Escape", async () => {
  await fire(SHOW, ...DRAFT, { type: "Commenting", on: true });
  // In the comment box Esc ends the comment (vf-25); the take goes on.
  const input = host.querySelector<HTMLInputElement>(".wo-comment input")!;
  await key(input, "Escape");
  expect(h.commands).not.toContain("overlayEsc");
  expect(h.commands).not.toContain("cancel");
  expect(h.invoked).toContain("end_comment");
});

test("the agent: Shift+Esc stops all and plain Esc cancels, as they did", async () => {
  await fire(SHOW, { type: "AgentStart" });
  await esc(true);
  expect(h.invoked).toContain("agent_overlay_stop_all");
  expect(h.commands).toEqual([]);
  await esc();
  expect(h.commands).toEqual(["cancel"]);
});

test("the Discard button still cancels (buttons and the tray keep Cancel)", async () => {
  await fire(SHOW, ...DRAFT);
  const discard = Array.from(host.querySelectorAll("button")).find((b) => b.textContent?.trim() === en.overlay.discard)!;
  await act(async () => discard.click());
  await flush();
  expect(h.commands).toEqual(["cancel"]);
});
