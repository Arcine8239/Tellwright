// @vitest-environment happy-dom
// vc-hunt-M21: every settings dropdown is named by its setting's visible title, so a screen reader
// says what is being chosen, not only the current value. This walks all 11 dropdowns in Settings
// and finds none unnamed.
import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => {
  const noop = async () => {};
  return {
    noop,
    checkCustomSounds: () => {},
    settings: {
      // TypingTool only shows on Linux with direct typing.
      paste_method: "direct",
      typing_tool: "auto",
      log_level: "debug",
      theme: "system",
      app_language: "en",
    } as Record<string, unknown>,
  };
});

vi.mock("@tauri-apps/plugin-os", () => ({
  type: () => "linux",
  locale: async () => "en-US",
}));
vi.mock("@/i18n", () => ({
  SUPPORTED_LANGUAGES: [{ code: "en", name: "English", nativeName: "English" }],
  getSupportedLanguage: (code?: string | null) => code ?? null,
}));
vi.mock("@/hooks/useSettings", () => ({
  useSettings: () => ({
    settings: h.settings,
    getSetting: (k: string) => h.settings[k],
    updateSetting: h.noop,
    resetSetting: h.noop,
    refreshSettings: h.noop,
    isUpdating: () => false,
    isLoading: false,
    audioDevices: [{ index: "default", name: "Default", is_default: true }],
    outputDevices: [{ index: "default", name: "Default", is_default: true }],
    refreshAudioDevices: h.noop,
    refreshOutputDevices: h.noop,
  }),
}));
vi.mock("@/stores/settingsStore", () => ({
  useSettingsStore: (pick: (s: unknown) => unknown) =>
    pick({
      playTestSound: h.noop,
      customSounds: { start: false, stop: false },
      checkCustomSounds: h.checkCustomSounds,
    }),
}));
vi.mock("@/bindings", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/bindings")>()),
  commands: new Proxy(
    {},
    {
      get: (_target, name) => async () => {
        if (name === "getAvailableTypingTools") return ["auto"];
        return { status: "ok", data: null };
      },
    },
  ),
}));

import { AppLanguageSelector } from "./AppLanguageSelector";
import { AutoSubmit } from "./AutoSubmit";
import { ClipboardHandlingSetting } from "./ClipboardHandling";
import { MicrophoneSelector } from "./MicrophoneSelector";
import { OutputDeviceSelector } from "./OutputDeviceSelector";
import { PasteMethodSetting } from "./PasteMethod";
import { SoundPicker } from "./SoundPicker";
import { ThemeSelector } from "./ThemeSelector";
import { TypingToolSetting } from "./TypingTool";
import { KeyboardImplementationSelector } from "./debug/KeyboardImplementationSelector";
import { LogLevelSelector } from "./debug/LogLevelSelector";

/** The English text at a dotted key of the en translation. */
const tr = (key: string): string =>
  key.split(".").reduce<unknown>((node, part) => (node as Record<string, unknown>)[part], en) as string;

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
  host = document.createElement("div");
  document.body.appendChild(host);
});
afterEach(async () => {
  await act(async () => root?.unmount());
  root = null;
  host.remove();
});

/** The accessible names of the dropdowns (button comboboxes) a setting renders. */
const namesIn = async (el: ReactElement): Promise<(string | null)[]> => {
  await act(async () => root?.unmount());
  root = createRoot(host);
  await act(async () => root!.render(el));
  return [...host.querySelectorAll('button[role="combobox"]')].map((c) => {
    const label = c.getAttribute("aria-label");
    if (label) return label;
    const by = c.getAttribute("aria-labelledby");
    return by ? by.split(" ").map((id) => document.getElementById(id)?.textContent ?? "").join(" ").trim() : null;
  });
};

// d149: the acceleration and voice-activity dropdowns left with the old speech engine.
const CASES: [string, () => ReactElement, string[]][] = [
  ["App language", () => <AppLanguageSelector />, ["appLanguage.title"]],
  ["Auto submit", () => <AutoSubmit />, ["settings.advanced.autoSubmit.title"]],
  ["Clipboard handling", () => <ClipboardHandlingSetting />, ["settings.advanced.clipboardHandling.title"]],
  ["Microphone", () => <MicrophoneSelector />, ["settings.sound.microphone.title"]],
  ["Output device", () => <OutputDeviceSelector />, ["settings.sound.outputDevice.title"]],
  ["Paste method", () => <PasteMethodSetting />, ["settings.advanced.pasteMethod.title"]],
  [
    "Sound theme",
    () => <SoundPicker label={tr("settings.debug.soundTheme.label")} description="" />,
    ["settings.debug.soundTheme.label"],
  ],
  ["Theme", () => <ThemeSelector />, ["theme.title"]],
  ["Typing tool", () => <TypingToolSetting />, ["settings.advanced.typingTool.title"]],
  ["Keyboard implementation", () => <KeyboardImplementationSelector />, ["settings.debug.keyboardImplementation.title"]],
  ["Log level", () => <LogLevelSelector />, ["settings.debug.logLevel.title"]],
];

test("every settings dropdown is named by its setting's title (11 in all, none unnamed)", async () => {
  let total = 0;
  for (const [setting, render, keys] of CASES) {
    const names = await namesIn(render());
    total += names.length;
    expect({ setting, names }).toEqual({ setting, names: keys.map(tr) });
  }
  expect(total).toBe(11);
});
