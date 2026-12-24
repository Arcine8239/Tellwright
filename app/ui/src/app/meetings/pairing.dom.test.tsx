// @vitest-environment happy-dom
// Decision 237: the listener is wired, and nothing listens until the user pairs. The switch in
// meeting settings is that pairing; the port and code show only while it is on.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({ state: "Off", portTaken: false, sets: [] as boolean[], pairingAsked: 0 }));

vi.mock("@/ipc", () => {
  const ok = (data: unknown) => ({ status: "ok", data });
  return {
    ipc: {
      meeting: {
        meetingUserNameGet: async () => ok("Sam"),
        meetingKeepAudioGet: async () => ok(false),
        meetingExtensionGet: async () => ok(h.state),
        meetingExtensionSet: async (on: boolean) => {
          h.sets.push(on);
          if (on && h.portTaken) return { status: "error", error: "Couldn't listen on 127.0.0.1:47821" };
          h.state = on ? "Listening" : "Off";
          return ok(null);
        },
        meetingPairingGet: async () => {
          h.pairingAsked += 1;
          return ok({ port: 47821, token: "pair-7f3a" });
        },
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
};
const pairSwitch = () => host.querySelector<HTMLButtonElement>('[role="switch"][aria-labelledby="pair-extension"]')!;
const toggle = async () => {
  await act(async () => pairSwitch().click());
  await flush();
};
const code = () => host.textContent?.includes("pair-7f3a") ?? false;

beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({ lng: "en", resources: { en: { translation: en } } });
});

beforeEach(() => {
  h.state = "Off";
  h.portTaken = false;
  h.sets = [];
  h.pairingAsked = 0;
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

describe("pairing the browser extension", () => {
  it("is off until the user turns it on: no port, no code, none asked for", async () => {
    await render();
    expect(pairSwitch().getAttribute("aria-checked")).toBe("false");
    expect(code()).toBe(false);
    expect(h.pairingAsked).toBe(0);
    expect(h.sets).toEqual([]);
  });

  it("turned on, shows the port and code to paste", async () => {
    await render();
    await toggle();
    expect(h.sets).toEqual([true]);
    expect(pairSwitch().getAttribute("aria-checked")).toBe("true");
    expect(host.textContent).toContain("47821");
    expect(code()).toBe(true);
  });

  it("a port that is taken leaves it off and says so", async () => {
    h.portTaken = true;
    await render();
    await toggle();
    expect(pairSwitch().getAttribute("aria-checked")).toBe("false");
    expect(host.textContent).toContain(en.meetings.errors.pairing);
    expect(code()).toBe(false);
  });

  it("vb-listener-M1: paired with the port taken says so, and shows no code", async () => {
    h.state = "NotListening";
    await render();
    expect(pairSwitch().getAttribute("aria-checked")).toBe("true");
    expect(host.textContent).toContain(en.meetings.errors.pairing);
    expect(code()).toBe(false);
    expect(h.pairingAsked).toBe(0);
    // Free again: trying again shows the code.
    h.state = "Listening";
    const retry = [...host.querySelectorAll("button")].find((b) => b.textContent === en.meetings.retry)!;
    await act(async () => retry.click());
    await flush();
    expect(host.textContent).not.toContain(en.meetings.errors.pairing);
    expect(code()).toBe(true);
  });

  it("vb-listener-L3: says captions are sent and saved", () => {
    expect(en.meetings.prefs.extensionHelp).toMatch(/captions \(what people say\)/);
    expect(en.meetings.prefs.extensionHelp).toMatch(/saves them with the meeting's audio/);
  });

  it("already paired, shows the code; turned off, it goes", async () => {
    h.state = "Listening";
    await render();
    expect(code()).toBe(true);
    await toggle();
    expect(h.sets).toEqual([false]);
    expect(code()).toBe(false);
  });
});
