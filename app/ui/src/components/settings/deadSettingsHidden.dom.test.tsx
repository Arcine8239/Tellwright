// @vitest-environment happy-dom
// d-M1 (CoS ruling): Windows dictation reads none of Paste method, Typing tool, Clipboard handling,
// Auto submit, Append trailing space or Mute while recording, so Settings hides all six there.
// vb-ds-L1: no OS reads them either. Five are read nowhere, and paste_method only by the Linux
// settings migration and Linux clipboard helpers that nothing calls. So Settings hides all six on
// every OS, with no Output or Transcription group. The components, keys, bindings and setters stay.
// Orchestrator (dead settings, A): the same for the sound switch, output device and volume (the app
// plays no start or stop sound), the Experimental group and its keyboard implementation (the old
// shortcuts it drives are never registered), and Debug's sound theme, paste delays, reliable paste
// and recording buffer (nothing reads them). Saved values stay; only the controls and search go.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  os: "windows" as string,
  settings: {} as Record<string, unknown>,
  stub: (name: string) => ({ [name]: () => null }),
  // Renders a marker, so the test sees whether the page mounts the setting at all.
  shown: (name: string) => ({ [name]: () => `[setting:${name}]` }),
}));

vi.mock("@tauri-apps/plugin-os", () => ({
  type: () => h.os,
  platform: () => h.os,
}));
vi.mock("../../hooks/useSettings", () => ({
  useSettings: () => ({
    getSetting: (k: string) => h.settings[k],
    audioFeedbackEnabled: false,
    updateSetting: async () => {},
    resetSetting: async () => {},
    isUpdating: () => false,
  }),
}));
// The six d-M1 settings.
vi.mock("./PasteMethod", () => h.shown("PasteMethodSetting"));
vi.mock("./TypingTool", () => h.shown("TypingToolSetting"));
vi.mock("./ClipboardHandling", () => h.shown("ClipboardHandlingSetting"));
vi.mock("./AutoSubmit", () => h.shown("AutoSubmit"));
vi.mock("./AppendTrailingSpace", () => h.shown("AppendTrailingSpace"));
vi.mock("./MuteWhileRecording", () => h.shown("MuteWhileRecording"));
// Everything else on the two pages is out of scope here.
vi.mock("./MicrophoneSelector", () => h.stub("MicrophoneSelector"));
vi.mock("./OutputDeviceSelector", () => h.shown("OutputDeviceSelector"));
vi.mock("./AudioFeedback", () => h.shown("AudioFeedback"));
vi.mock("./VolumeSlider", () => h.shown("VolumeSlider"));
vi.mock("./StartHidden", () => h.stub("StartHidden"));
vi.mock("./AutostartToggle", () => h.stub("AutostartToggle"));
vi.mock("./KeepDictations", () => h.stub("KeepDictations"));
vi.mock("./ShowTrayIcon", () => h.stub("ShowTrayIcon"));
vi.mock("./ExperimentalToggle", () => h.shown("ExperimentalToggle"));
vi.mock("./debug/KeyboardImplementationSelector", () =>
  h.shown("KeyboardImplementationSelector"),
);
vi.mock("./SoundPicker", () => h.shown("SoundPicker"));
vi.mock("./debug/PasteDelay", () => h.shown("PasteDelay"));
vi.mock("./debug/ReliablePaste", () => h.shown("ReliablePasteToggle"));
vi.mock("./debug/RecordingBuffer", () => h.shown("RecordingBuffer"));
vi.mock("./debug/LogLevelSelector", () => h.stub("LogLevelSelector"));
vi.mock("./debug/LiveLogViewer", () => h.stub("LiveLogViewer"));
vi.mock("./debug/WhatsNewPreview", () => h.stub("WhatsNewPreview"));
vi.mock("./debug/KeyboardDiagnostic", () => h.stub("KeyboardDiagnostic"));

import { GeneralSettings } from "./general/GeneralSettings";
import { DebugSettings } from "./debug/DebugSettings";
import { SETTING_NAMES } from "../shell/settingsIndex";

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
const marks = () =>
  [...(host.textContent ?? "").matchAll(/\[setting:(\w+)\]/g)].map((m) => m[1]);

const DEAD = [
  "PasteMethodSetting",
  "TypingToolSetting",
  "ClipboardHandlingSetting",
  "AutoSubmit",
  "AppendTrailingSpace",
  "MuteWhileRecording",
];
const renderBoth = async () => {
  await render(<GeneralSettings />);
};

test.each(["windows", "macos", "linux"])(
  "%s shows none of the six settings and no Output or Transcription group",
  async (os) => {
    h.os = os;
    h.settings = { experimental_enabled: true, paste_method: "direct" };
    await renderBoth();
    expect(marks().filter((m) => DEAD.includes(m))).toEqual([]);
    expect(headings()).not.toContain("Output");
    // Since d149, append trailing space is the Transcription group's only setting: no empty group.
    expect(headings()).not.toContain("Transcription");
    expect(headings()).toContain("Sound");
  },
);

const DOES_NOTHING = [
  "AudioFeedback",
  "OutputDeviceSelector",
  "VolumeSlider",
  "ExperimentalToggle",
  "KeyboardImplementationSelector",
  "SoundPicker",
  "PasteDelay",
  "ReliablePasteToggle",
  "RecordingBuffer",
];

test.each(["windows", "macos", "linux"])("%s shows no control that does nothing", async (os) => {
  h.os = os;
  h.settings = { experimental_enabled: true, debug_mode: true };
  await render(
    <>
      <GeneralSettings />
      <DebugSettings />
    </>,
  );
  expect(marks().filter((m) => DOES_NOTHING.includes(m))).toEqual([]);
  expect(headings()).not.toContain(en.settings.advanced.groups.experimental);
});

test("search names none of them", () => {
  const gone = [
    "settings.sound.audioFeedback.label",
    "settings.sound.outputDevice.title",
    "settings.sound.volume.title",
    "settings.advanced.experimentalToggle.label",
    "settings.debug.keyboardImplementation.title",
    "settings.debug.soundTheme.label",
    "settings.debug.pasteDelay.title",
    "settings.debug.pasteDelayAfter.title",
    "settings.debug.reliablePaste.title",
    "settings.debug.recordingBuffer.title",
  ];
  expect(Object.values(SETTING_NAMES).flat().filter((name) => gone.includes(name))).toEqual([]);
});
