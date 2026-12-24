// @vitest-environment happy-dom
// The Dictation page's banner names the registered key and follows a change; with none known it says
// the sentence without one.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({ binds: [] as { action: string; binding: string }[] }));
vi.mock("@/hooks/useSettings", () => ({
  useSettings: () => ({ getSetting: () => ({ transcribe: { current_binding: "ctrl+space" } }) }),
}));
vi.mock("@/ipc", () => ({
  ipc: {
    settings: {
      getKeybinds: async () => ({ status: "ok", data: h.binds }),
      setKeybinds: async (next: typeof h.binds) => ((h.binds = next), { status: "ok", data: null }),
      getModeTable: async () => ({ status: "ok", data: [] }),
      getComments: async () => ({ status: "ok", data: [] }),
    },
  },
}));

import { saveKeybinds } from "@/hooks/useKeybinds";
import { DictationHome } from "./Home";

beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({
    resources: { en: { translation: en } },
    lng: "en",
    interpolation: { escapeValue: false },
    react: { useSuspense: false },
  });
});
let root: Root;
let el: HTMLDivElement;
beforeEach(() => {
  h.binds = [{ action: "dictation", binding: "ctrl+alt+d" }];
  el = document.body.appendChild(document.createElement("div"));
  root = createRoot(el);
});
afterEach(() => {
  act(() => root.unmount());
  el.remove();
});
const show = () =>
  act(async () =>
    root.render(
      <DictationHome modes={{ load: { state: "ready", data: [] }, reload: () => {}, set: () => {} }} onOpenMode={() => {}} onOpen={() => {}} />,
    ),
  );
const keys = () => el.querySelector(".ds-banner__keys .w-kbd-group")?.getAttribute("aria-label") ?? null;

it("names the registered key, and follows a change", async () => {
  await show();
  expect(keys()).toBe("Ctrl plus Alt plus D");
  await act(async () => void (await saveKeybinds([{ action: "dictation", binding: "ctrl+alt+g" }])));
  expect(keys()).toBe("Ctrl plus Alt plus G");
});

it("with no key known, says it without one", async () => {
  h.binds = [];
  await show();
  expect(keys()).toBeNull();
  expect(el.textContent).toContain("Press your dictation key in any text box, speak, then press Enter.");
});
