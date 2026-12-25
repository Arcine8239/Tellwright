// @vitest-environment happy-dom
// d281: the installed app ships the browser extension (resources/meet-extension) and says how to load it. The folder
// and the steps show with the port and code, only while the extension is paired and listening.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  state: "Listening",
  folder: "C:\\Users\\you\\Whisper-extension",
  noPath: false,
  noReveal: false,
  asked: [] as string[],
  revealed: [] as string[],
}));

// The core copies the extension to one folder outside the install, so an update doesn't break what Chrome loaded.
vi.mock("@tauri-apps/api/core", () => ({
  invoke: async (command: string) => {
    h.asked.push(command);
    if (command !== "meet_extension_dir") throw new Error(`no ${command} here`);
    if (h.noPath) throw new Error("no folder");
    return h.folder;
  },
}));
vi.mock("@tauri-apps/plugin-opener", () => ({
  revealItemInDir: async (p: string) => {
    if (h.noReveal) throw new Error("the system cannot find the file");
    h.revealed.push(p);
  },
}));
vi.mock("@/ipc", () => {
  const ok = (data: unknown) => ({ status: "ok", data });
  return {
    ipc: {
      meeting: {
        meetingUserNameGet: async () => ok("Sam"),
        meetingKeepAudioGet: async () => ok(false),
        meetingExtensionGet: async () => ok(h.state),
        meetingExtensionSet: async () => ok(null),
        meetingPairingGet: async () => ok({ port: 47821, token: "pair-7f3a" }),
      },
    },
  };
});

import { MeetingSettings } from "./MeetingSettings";

let root: Root;
let host: HTMLElement;
const flush = () => act(async () => void (await new Promise((r) => setTimeout(r, 0))));
const render = async () => {
  act(() => root.render(<MeetingSettings />));
  await flush();
  await flush();
};
const text = () => host.textContent ?? "";
const showFolder = () => Array.from(host.querySelectorAll("button")).find((b) => b.textContent?.startsWith("Show folder"));

beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({ lng: "en", resources: { en: { translation: en } } });
});
beforeEach(() => {
  h.state = "Listening";
  h.folder = "C:\\Users\\you\\Whisper-extension";
  h.noPath = false;
  h.noReveal = false;
  h.asked = [];
  h.revealed = [];
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

describe("the shipped browser extension", () => {
  it("shows the folder to load and the steps, with the port and code", async () => {
    await render();
    expect(h.asked).toContain("meet_extension_dir");
    expect(text()).toContain("C:\\Users\\you\\Whisper-extension");
    expect(text()).not.toContain("manifest.json");
    expect(text()).toContain("chrome://extensions");
    expect(text()).toContain("Load unpacked");
  });

  it("drops Windows' verbatim prefix from the folder it shows", async () => {
    h.folder = "\\\\?\\C:\\Users\\you\\Whisper-extension";
    await render();
    expect(text()).toContain("C:\\Users\\you\\Whisper-extension");
    expect(text()).not.toContain("\\\\?\\");
  });

  it("Show folder opens the folder with the manifest in it", async () => {
    await render();
    await act(async () => showFolder()!.click());
    await flush();
    expect(h.revealed).toEqual(["C:\\Users\\you\\Whisper-extension\\manifest.json"]);
  });

  it("says so when the folder can't be opened", async () => {
    h.noReveal = true;
    await render();
    await act(async () => showFolder()!.click());
    await flush();
    expect(text()).toContain("Couldn't open the extension folder. Reinstall Tellwright if it's missing.");
  });

  it("keeps the port and code when the folder path can't be worked out", async () => {
    h.noPath = true;
    await render();
    expect(text()).toContain("pair-7f3a");
    expect(showFolder()).toBeUndefined();
  });

  it("shows nothing about the folder while the extension is off", async () => {
    h.state = "Off";
    await render();
    expect(text()).not.toContain("Whisper-extension");
    expect(showFolder()).toBeUndefined();
  });
});
