// @vitest-environment happy-dom
// vc-hunt-L8: a portable copy never touches the login entry (it is the installed copy's), so its
// "Start Whisper with Windows" switch is off, can't be turned, and says why. The installed copy's
// switch is unchanged.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  portable: false,
  settings: {} as Record<string, unknown>,
}));

vi.mock("@/bindings", () => ({
  commands: { isPortable: async () => h.portable },
}));
vi.mock("../../hooks/useSettings", () => ({
  useSettings: () => ({
    getSetting: (k: string) => h.settings[k],
    updateSetting: async () => {},
    isUpdating: () => false,
  }),
}));

import { AutostartToggle } from "./AutostartToggle";

const A = en.settings.advanced.autostart;

beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({ resources: { en: { translation: en } }, lng: "en", interpolation: { escapeValue: false } });
});

let root: Root | null = null;
let host: HTMLElement;
beforeEach(() => {
  for (const k of Object.keys(h.settings)) delete h.settings[k];
  host = document.createElement("div");
  document.body.appendChild(host);
});
afterEach(async () => {
  await act(async () => root?.unmount());
  root = null;
  host.remove();
});

const mount = async () => {
  root = createRoot(host);
  await act(async () => root!.render(<AutostartToggle />));
};
const toggle = () => host.querySelector('[role="switch"]') as HTMLInputElement;
/** The switch's description, as a screen reader reads it (aria-describedby). */
const described = () => document.getElementById(toggle().getAttribute("aria-describedby") ?? "")?.textContent;

describe("Settings › Start Tellwright with Windows (vc-hunt-L8)", () => {
  it("a portable copy's switch is off, disabled, and says why", async () => {
    h.portable = true;
    h.settings.autostart_enabled = true;
    await mount();
    expect(toggle().disabled).toBe(true);
    expect(toggle().checked).toBe(false);
    expect(described()).toBe(A.portable);
  });

  it("the installed copy's switch shows the setting and can be turned", async () => {
    h.portable = false;
    h.settings.autostart_enabled = true;
    await mount();
    expect(toggle().disabled).toBe(false);
    expect(toggle().checked).toBe(true);
    expect(described()).toBe(A.description);
  });
});
