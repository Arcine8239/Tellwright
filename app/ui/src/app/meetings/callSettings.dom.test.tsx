// @vitest-environment happy-dom
// d264 zoom-5 (CL 1.6): Meetings settings, Calls: Detect calls and Ask / Always / Never per call app. Per-app choices
// are disabled, not hidden, while detection is off; a save that fails puts the old choice back and says so; a core
// with no call detection shows no Calls section at all.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  state: null as null | { detect: boolean; apps: { id: string; name: string; mode: string }[] },
  calls: [] as unknown[][],
  failSave: false,
  missing: false,
}));
vi.mock("./callModes", () => ({
  callSettings: {
    get: async () => {
      if (h.missing) return null;
      return structuredClone(h.state);
    },
    setDetect: async (on: boolean) => {
      h.calls.push(["detect", on]);
      if (h.failSave) throw "no";
    },
    setApp: async (app: string, mode: string) => {
      h.calls.push(["app", app, mode]);
      if (h.failSave) throw "no";
    },
  },
}));

import { CallSettings } from "./CallSettings";

let root: Root;
let host: HTMLElement;
beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({ lng: "en", resources: { en: { translation: en } }, interpolation: { escapeValue: false } });
});
beforeEach(async () => {
  h.state = { detect: true, apps: [{ id: "zoom", name: "Zoom", mode: "ask" }] };
  h.calls = [];
  h.failSave = false;
  h.missing = false;
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  await act(async () => root.render(<CallSettings />));
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

const sw = () => host.querySelector<HTMLButtonElement>('[role="switch"]')!;
const radio = (name: string) => [...host.querySelectorAll<HTMLButtonElement>('[role="radio"]')].find((b) => b.textContent === name)!;

test("shows Detect calls on by default, with the one-line note that it looks at windows and audio and never the screen", () => {
  expect(host.querySelector("h2")?.textContent).toBe("Calls");
  expect(sw().getAttribute("aria-checked")).toBe("true");
  expect(sw().getAttribute("aria-describedby")).toBe("call-detect-hint");
  expect(host.querySelector("#call-detect-hint")?.textContent).toContain("never reads the screen");
});

test("Zoom's choice is a radio group named for the app, Ask picked, in the order Ask, Always, Never", () => {
  const group = host.querySelector('[role="radiogroup"]')!;
  expect(group.getAttribute("aria-label")).toBe("Zoom: when a call starts");
  expect([...group.querySelectorAll('[role="radio"]')].map((b) => b.textContent)).toEqual(["Ask", "Always", "Never"]);
  expect(radio("Ask").getAttribute("aria-checked")).toBe("true");
});

test("choosing Always saves it for that app", async () => {
  await act(async () => radio("Always").click());
  expect(h.calls).toEqual([["app", "zoom", "always"]]);
  expect(radio("Always").getAttribute("aria-checked")).toBe("true");
});

test("turning detection off disables the per-app choices (they stay on screen) and says to turn it on first", async () => {
  await act(async () => sw().click());
  expect(h.calls).toEqual([["detect", false]]);
  expect(host.querySelector("fieldset")!.disabled).toBe(true);
  expect(radio("Ask")).toBeDefined();
  expect(host.textContent).toContain("Turn on Detect calls first.");
});

test("a save that fails puts the old choice back and says it wasn't saved", async () => {
  h.failSave = true;
  await act(async () => radio("Never").click());
  expect(radio("Ask").getAttribute("aria-checked")).toBe("true");
  expect(host.textContent).toContain(en.meetings.errors.prefsSave);
});

test("a core with no call detection shows no Calls section", async () => {
  await act(async () => root.unmount());
  h.missing = true;
  root = createRoot(host);
  await act(async () => root.render(<CallSettings />));
  expect(host.querySelector('[data-testid="call-settings"]')).toBeNull();
});
