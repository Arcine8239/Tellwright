// @vitest-environment happy-dom
// d258: "Write numbers as digits", a switch in Settings › General. One setting
// (AppSettings.write_numbers_as_digits, default on: a settings file without the key reads on). The page shows
// the stored value, the real store writes it through the core's setter, and a refused write puts it back.
// The rule itself (spoken numbers to digits) is Agent AI's, in whisper-ai; this is the switch.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  /** What the core's get_app_settings answers: the stored settings. */
  stored: {} as Record<string, unknown>,
  calls: [] as [string, unknown][],
  refuse: false,
}));

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@/bindings", () => {
  const commands = {
    getAppSettings: async () => ({ status: "ok", data: { ...h.stored } }),
    getDefaultSettings: async () => ({ status: "ok", data: { write_numbers_as_digits: true } }),
    checkCustomSounds: async () => ({ start: false, stop: false }),
    changeWriteNumbersAsDigitsSetting: async (enabled: boolean) => {
      h.calls.push(["changeWriteNumbersAsDigitsSetting", enabled]);
      if (h.refuse) return { status: "error", error: "database is locked" };
      h.stored = { ...h.stored, write_numbers_as_digits: enabled };
      return { status: "ok", data: null };
    },
  };
  return { commands };
});
// The other rows on the General page are not what is tested here.
vi.mock("./MicrophoneSelector", () => ({ MicrophoneSelector: () => null }));
vi.mock("./AudioFeedback", () => ({ AudioFeedback: () => null }));
vi.mock("./OutputDeviceSelector", () => ({ OutputDeviceSelector: () => null }));
vi.mock("./VolumeSlider", () => ({ VolumeSlider: () => null }));
vi.mock("./AutostartToggle", () => ({ AutostartToggle: () => null }));
vi.mock("./StartHidden", () => ({ StartHidden: () => null }));
vi.mock("./KeepDictations", () => ({ KeepDictations: () => null }));
vi.mock("./OldDictationHistory", () => ({ OldDictationHistory: () => null }));

import { useSettingsStore } from "@/stores/settingsStore";
import { WriteNumbersAsDigits } from "./WriteNumbersAsDigits";
import { GeneralSettings } from "./general/GeneralSettings";
import { settingsRepairedLines } from "@/lib/settingsRepaired";

const S = (en.settings as unknown as Record<string, { title: string; writeNumbers: { label: string; description: string } }>).dictatedText;

beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({ resources: { en: { translation: en } }, lng: "en", interpolation: { escapeValue: false } });
});

let root: Root | null = null;
let host: HTMLElement;
beforeEach(() => {
  h.stored = {};
  h.calls = [];
  h.refuse = false;
  useSettingsStore.setState({ settings: null, defaultSettings: null, isLoading: true, isUpdating: {} });
  host = document.createElement("div");
  document.body.appendChild(host);
});
afterEach(async () => {
  await act(async () => root?.unmount());
  root = null;
  host.remove();
});

const mount = async (node: React.ReactElement) => {
  root = createRoot(host);
  await act(async () => root!.render(node));
  // the store's first read of the core's settings
  await act(async () => {
    await new Promise((r) => setTimeout(r, 0));
  });
};
const sw = () => host.querySelector<HTMLInputElement>('[role="switch"]')!;
const described = () => document.getElementById(sw().getAttribute("aria-describedby") ?? "")?.textContent;
const flush = () => act(async () => void (await new Promise((r) => setTimeout(r, 0))));

describe("Settings › Write numbers as digits (d258)", () => {
  it("is a labelled switch with its explanation, in the English file", async () => {
    await mount(<WriteNumbersAsDigits />);
    expect(S?.writeNumbers.label).toBe("Write numbers as digits");
    expect(host.textContent).toContain(S.writeNumbers.label);
    expect(described()).toBe(S.writeNumbers.description);
  });

  it("is on when the settings file has no such key (an existing install, the default)", async () => {
    h.stored = { theme: "system" };
    await mount(<WriteNumbersAsDigits />);
    expect(sw().checked).toBe(true);
  });

  it("shows the stored value: a stored false is off, a stored true is on", async () => {
    h.stored = { write_numbers_as_digits: false };
    await mount(<WriteNumbersAsDigits />);
    expect(sw().checked).toBe(false);
    await act(async () => root?.unmount());
    root = null;
    useSettingsStore.setState({ settings: null, isLoading: true });
    h.stored = { write_numbers_as_digits: true };
    await mount(<WriteNumbersAsDigits />);
    expect(sw().checked).toBe(true);
  });

  it("turning it off writes false through the core's setter and shows it off", async () => {
    h.stored = { write_numbers_as_digits: true };
    await mount(<WriteNumbersAsDigits />);
    await act(async () => sw().click());
    await flush();
    expect(h.calls).toEqual([["changeWriteNumbersAsDigitsSetting", false]]);
    expect(sw().checked).toBe(false);
    expect(h.stored.write_numbers_as_digits).toBe(false);
  });

  it("turning it on from a stored false writes true", async () => {
    h.stored = { write_numbers_as_digits: false };
    await mount(<WriteNumbersAsDigits />);
    await act(async () => sw().click());
    await flush();
    expect(h.calls).toEqual([["changeWriteNumbersAsDigitsSetting", true]]);
    expect(sw().checked).toBe(true);
  });

  it("a refused write puts the switch back to what is stored", async () => {
    h.stored = { write_numbers_as_digits: true };
    h.refuse = true;
    await mount(<WriteNumbersAsDigits />);
    await act(async () => sw().click());
    await flush();
    expect(h.calls).toEqual([["changeWriteNumbersAsDigitsSetting", false]]);
    expect(sw().checked).toBe(true);
  });

  it("is keyboard reachable: a native switch, in the tab order, not disabled", async () => {
    await mount(<WriteNumbersAsDigits />);
    expect(sw().tagName).toBe("INPUT");
    expect(sw().disabled).toBe(false);
    expect(sw().tabIndex).toBeGreaterThanOrEqual(0);
    sw().focus();
    expect(document.activeElement).toBe(sw());
  });

  it("sits on the General page, in its own group", async () => {
    await mount(<GeneralSettings />);
    expect(S?.title).toBe("Dictated text");
    const group = Array.from(host.querySelectorAll("h2, h3, h4, [role=heading]")).find((x) => x.textContent === S.title);
    expect(group, `a group titled ${S?.title}`).toBeTruthy();
    expect(host.textContent).toContain(S.writeNumbers.label);
  });

  it("a reset of this field names it with its page in the settings-repaired notice", () => {
    const t = i18n.t.bind(i18n);
    const lines = settingsRepairedLines(t, ["write_numbers_as_digits"]);
    expect(lines).toHaveLength(1);
    expect(lines[0]).toContain(S?.writeNumbers.label);
    expect(lines[0]).toContain(en.sidebar.settingsLabel);
    expect(lines[0]).toContain(en.sidebar.general);
  });
});
