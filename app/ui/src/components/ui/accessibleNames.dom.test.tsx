// @vitest-environment happy-dom
// vc-hunt-L30: icon buttons say what they do, in the app's language. The sound preview's name says
// which sound it plays, and the info icon's "More information" comes from the translation, not a
// hardcoded English string.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  settings: {} as Record<string, unknown>,
  noop: async () => {},
  checkCustomSounds: () => {},
}));

vi.mock("@/hooks/useSettings", () => ({
  useSettings: () => ({
    getSetting: (k: string) => h.settings[k],
    updateSetting: h.noop,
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

import { InfoTooltip } from "./InfoTooltip";
import { SoundPicker } from "../settings/SoundPicker";

const SOUND_THEME = "Sound theme";
const DESCRIBED = "Explains the setting";

// A second language whose words differ from English, to show the names are translated.
const xx = { common: { moreInformation: "Mehr Informationen" } };

let host: HTMLDivElement;
let root: Root | null = null;
beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({
    resources: { en: { translation: en }, xx: { translation: xx } },
    lng: "en",
    // Test files in one process share i18next, and the app's own init names English only (d179).
    supportedLngs: ["en", "xx"],
    fallbackLng: "en",
    interpolation: { escapeValue: false },
    react: { useSuspense: false },
  });
});
beforeEach(async () => {
  await i18n.changeLanguage("en");
  h.settings = {};
  host = document.createElement("div");
  document.body.appendChild(host);
});
afterEach(async () => {
  await act(async () => root?.unmount());
  root = null;
  host.remove();
});

/** The preview button: the one right after the sound dropdown (the info icon comes before it). */
const preview = () => host.querySelector('[role="combobox"]')!.parentElement!.nextElementSibling as HTMLButtonElement;

const render = async (el: React.ReactElement) => {
  root = createRoot(host);
  await act(async () => root!.render(el));
};

describe("the sound preview button (vc-hunt-L30)", () => {
  it("is named for the sound it plays", async () => {
    h.settings.sound_theme = "pop";
    await render(<SoundPicker label={SOUND_THEME} description={DESCRIBED} />);
    const play = preview();
    expect(play.getAttribute("aria-label")).toBe("Play Pop");
  });

  it("follows the chosen sound", async () => {
    h.settings.sound_theme = "marimba";
    await render(<SoundPicker label={SOUND_THEME} description={DESCRIBED} />);
    const play = preview();
    expect(play.getAttribute("aria-label")).toBe("Play Marimba");
  });
});

describe("the info icon (vc-hunt-L30)", () => {
  it("reads More information in English", async () => {
    await render(<InfoTooltip text={DESCRIBED} />);
    expect(host.querySelector("button")!.getAttribute("aria-label")).toBe("More information");
  });

  it("takes its name from the translation", async () => {
    await i18n.changeLanguage("xx");
    await render(<InfoTooltip text={DESCRIBED} />);
    expect(host.querySelector("button")!.getAttribute("aria-label")).toBe("Mehr Informationen");
  });
});
