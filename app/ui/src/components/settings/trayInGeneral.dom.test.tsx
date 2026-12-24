// @vitest-environment happy-dom
// "Show tray icon" was the Advanced page's only switch, so it sits in General under Startup and there
// is no Advanced page. An old link to it opens General (shell.dom.test.tsx has the searches).
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  updates: [] as [string, unknown][],
  stub: (name: string) => ({ [name]: () => null }),
}));

vi.mock("@tauri-apps/plugin-os", () => ({ type: () => "windows", platform: () => "windows" }));
vi.mock("../../hooks/useSettings", () => ({
  useSettings: () => ({
    getSetting: () => undefined,
    updateSetting: async (k: string, v: unknown) => {
      h.updates.push([k, v]);
    },
    resetSetting: async () => {},
    isUpdating: () => false,
  }),
}));
vi.mock("./MicrophoneSelector", () => h.stub("MicrophoneSelector"));
vi.mock("./WriteNumbersAsDigits", () => h.stub("WriteNumbersAsDigits"));
vi.mock("./StartHidden", () => h.stub("StartHidden"));
vi.mock("./AutostartToggle", () => h.stub("AutostartToggle"));
vi.mock("./KeepDictations", () => h.stub("KeepDictations"));
vi.mock("./OldDictationHistory", () => h.stub("OldDictationHistory"));

import { GeneralSettings } from "./general/GeneralSettings";
import { SETTINGS_PAGES, SETTING_NAMES } from "../shell/settingsIndex";
import { parseMainSection } from "@/app/mainSection";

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
beforeEach(() => {
  h.updates.length = 0;
  host = document.createElement("div");
  document.body.appendChild(host);
});
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  host.remove();
});

test("General's Startup group holds the tray icon switch, and it saves", async () => {
  root = createRoot(host);
  await act(async () => root!.render(<GeneralSettings />));
  const startup = [...host.querySelectorAll("h2")].find((e) => e.textContent === en.settings.startup.title)!;
  const group = startup.parentElement!.parentElement!;
  expect(group.textContent).toContain(en.settings.advanced.showTrayIcon.label);
  // Only the Startup group, not the whole page.
  expect(group.textContent).not.toContain(en.settings.privacy.title);
  const toggle = group.querySelector<HTMLInputElement>('[role="switch"], input[type="checkbox"]')!;
  await act(async () => toggle.click());
  expect(h.updates).toEqual([["show_tray_icon", false]]);
});

test("there is no Advanced page, and General holds its setting's name", () => {
  expect(SETTINGS_PAGES as readonly string[]).not.toContain("advanced");
  expect(SETTING_NAMES.general).toContain("settings.advanced.showTrayIcon.label");
});

test("an old link to the Advanced page opens General", () => {
  expect(parseMainSection("advanced")).toEqual({ section: "general" });
});
