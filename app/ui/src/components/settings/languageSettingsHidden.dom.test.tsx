// @vitest-environment happy-dom
// D1-FLOW (CoS rulings, with the language selector's): Preferred languages (General), Chinese script
// (General, t6-vf-156), Language detection (Advanced) and Debug's Language detection window no longer
// change dictation; only the --transcribe-file CLI and model picking read them. Settings drops all
// four, their components are deleted (t6-vf-157), and the saved values stay as they are.
import { existsSync } from "node:fs";
import { join } from "node:path";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  settings: {} as Record<string, unknown>,
  stub: (name: string) => ({ [name]: () => null }),
}));

vi.mock("@tauri-apps/plugin-os", () => ({ type: () => "windows" }));
vi.mock("../../hooks/useSettings", () => ({
  useSettings: () => ({
    getSetting: (k: string) => h.settings[k],
    audioFeedbackEnabled: false,
    updateSetting: async () => {},
    resetSetting: async () => {},
    isUpdating: () => false,
  }),
}));
// Everything else on the two pages is out of scope here.
vi.mock("./MicrophoneSelector", () => h.stub("MicrophoneSelector"));
vi.mock("./OutputDeviceSelector", () => h.stub("OutputDeviceSelector"));
vi.mock("./AudioFeedback", () => h.stub("AudioFeedback"));
vi.mock("./VolumeSlider", () => h.stub("VolumeSlider"));
vi.mock("./MuteWhileRecording", () => h.stub("MuteWhileRecording"));
vi.mock("./CustomWords", () => h.stub("CustomWords"));
vi.mock("./StartHidden", () => h.stub("StartHidden"));
vi.mock("./AutostartToggle", () => h.stub("AutostartToggle"));
vi.mock("./ShowTrayIcon", () => h.stub("ShowTrayIcon"));
vi.mock("./PasteMethod", () => h.stub("PasteMethodSetting"));
vi.mock("./TypingTool", () => h.stub("TypingToolSetting"));
vi.mock("./ClipboardHandling", () => h.stub("ClipboardHandlingSetting"));
vi.mock("./AutoSubmit", () => h.stub("AutoSubmit"));
vi.mock("./AppendTrailingSpace", () => h.stub("AppendTrailingSpace"));
vi.mock("./ExperimentalToggle", () => h.stub("ExperimentalToggle"));
vi.mock("./debug/KeyboardImplementationSelector", () =>
  h.stub("KeyboardImplementationSelector"),
);
vi.mock("./debug/LogLevelSelector", () => h.stub("LogLevelSelector"));
vi.mock("./debug/LiveLogViewer", () => h.stub("LiveLogViewer"));
vi.mock("./debug/PasteDelay", () => h.stub("PasteDelay"));
vi.mock("./debug/ReliablePaste", () => h.stub("ReliablePasteToggle"));
vi.mock("./debug/RecordingBuffer", () => h.stub("RecordingBuffer"));
vi.mock("./SoundPicker", () => h.stub("SoundPicker"));
vi.mock("./debug/WhatsNewPreview", () => h.stub("WhatsNewPreview"));
vi.mock("./debug/KeyboardDiagnostic", () => h.stub("KeyboardDiagnostic"));

import { GeneralSettings } from "./general/GeneralSettings";
import { DebugSettings } from "./debug/DebugSettings";

let host: HTMLDivElement;
let root: Root | null = null;
beforeAll(async () => {
  (
    globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
  ).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({
    resources: { en: { translation: en } },
    lng: "en",
    interpolation: { escapeValue: false },
    react: { useSuspense: false },
  });
});
beforeEach(() => {
  h.settings = {};
  host = document.createElement("div");
  document.body.appendChild(host);
});
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  host.remove();
});

const render = async (page: React.ReactElement) => {
  root = createRoot(host);
  await act(async () => root!.render(page));
};
const headings = () =>
  [...host.querySelectorAll("h2")].map((e) => e.textContent);
// The English titles the four settings had, and (t6-vf-162) their deleted keys' own names, which a
// re-added component would render raw.
const GONE = [
  /preferred languages/i,
  /chinese script/i,
  /limit auto to my languages/i,
  /language detection/i,
  /preferredLanguages|chineseScript|languageDetection|settings\.languages\./,
];
const shown = () => GONE.filter((re) => re.test(host.textContent ?? ""));

test("General shows no Preferred languages and no Chinese script, even for a Chinese speaker", async () => {
  h.settings = {
    spoken_languages: ["zh", "en"],
    chinese_script: "simplified",
  };
  await render(<GeneralSettings />);
  expect(shown()).toEqual([]);
  expect(headings()).not.toContain("Languages");
});

test("General shows no Language detection, even with Experimental on", async () => {
  // d149: the language detection setting itself is gone from the core with the old engine.
  h.settings = { experimental_enabled: true };
  await render(<GeneralSettings />);
  expect(shown()).toEqual([]);
});

test("Debug shows no Language detection window", async () => {
  h.settings = {};
  await render(<DebugSettings />);
  expect(shown()).toEqual([]);
});

test("the four settings' components are deleted", () => {
  for (const f of [
    "PreferredLanguages.tsx",
    "ChineseScript.tsx",
    "LanguageDetection.tsx",
    "debug/LanguageDetectionWindow.tsx",
    "../../hooks/useLanguageDetector.ts",
  ])
    expect(existsSync(join(__dirname, f)), f).toBe(false);
});
