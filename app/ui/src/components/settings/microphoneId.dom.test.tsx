// @vitest-environment happy-dom
// t6-23: Settings' microphone picker saves the device's id (dictation opens a device by id; a name
// broke every mic but Default). It still shows names, and a legacy stored name shows as picked.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  settings: {} as Record<string, unknown>,
  updates: [] as [string, unknown][],
}));

const desk = { index: "default", name: "Default", is_default: true };
const usb = { index: "{0.0.1.00000000}.{bbbb}", name: "USB headset", is_default: false };
const cam = { index: "{0.0.1.00000000}.{cccc}", name: "Webcam mic", is_default: false };

vi.mock("../../hooks/useSettings", () => ({
  useSettings: () => ({
    getSetting: (k: string) => h.settings[k],
    updateSetting: async (k: string, v: unknown) => {
      h.updates.push([k, v]);
    },
    resetSetting: async () => {},
    isUpdating: () => false,
    isLoading: false,
    audioDevices: [desk, usb, cam],
    refreshAudioDevices: async () => {},
  }),
}));

import { MicrophoneDropdown, MicrophoneSelector } from "./MicrophoneSelector";

beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({ resources: { en: { translation: en } }, lng: "en", interpolation: { escapeValue: false } });
});

let root: Root | null = null;
let host: HTMLElement;
beforeEach(() => {
  h.updates.length = 0;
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
  await act(async () => root!.render(<MicrophoneDropdown />));
};
const toggle = () => host.querySelector("button[aria-expanded]") as HTMLButtonElement;
const option = (label: string) =>
  [...host.querySelectorAll("button:not([aria-expanded])")].find((b) => b.textContent?.trim() === label) as HTMLButtonElement;

describe("Settings › Microphone (t6-23)", () => {
  it("the line under Microphone says what the choice is", async () => {
    root = createRoot(host);
    await act(async () => root!.render(<MicrophoneSelector descriptionMode="inline" />));
    expect(host.textContent).toContain("The one Tellwright listens to.");
  });

  it("picking a microphone saves its id, not its name", async () => {
    h.settings.selected_microphone = "default";
    await mount();
    await act(async () => toggle().click());
    await act(async () => option("USB headset").click());
    expect(h.updates).toEqual([["selected_microphone", usb.index]]);
  });

  it("a stored id shows that microphone's name", async () => {
    h.settings.selected_microphone = cam.index;
    await mount();
    expect(toggle().textContent).toContain("Webcam mic");
    expect(toggle().textContent).not.toContain("{");
  });

  it("a name stored before t6-23 still shows as picked", async () => {
    h.settings.selected_microphone = "USB headset";
    await mount();
    expect(toggle().textContent).toContain("USB headset");
  });

  it("the default shows as picked when stored as default or Default", async () => {
    for (const v of ["default", "Default"]) {
      h.settings.selected_microphone = v;
      await mount();
      expect(toggle().textContent).toContain("Default");
      await act(async () => root!.unmount());
      root = null;
    }
  });
});
