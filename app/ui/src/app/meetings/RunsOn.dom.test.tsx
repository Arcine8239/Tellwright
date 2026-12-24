// @vitest-environment happy-dom
import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";
import { RanOn, RunsOn } from "./RunsOn";

const h = vi.hoisted(() => ({
  runsOn: { local: true, name: "" } as { local: boolean; name: string },
  fail: false,
  changed: [] as (() => void)[],
}));

vi.mock("@/bindings", () => ({
  commands: {
    getAiConfig: async () =>
      h.fail
        ? { status: "error", error: "no" }
        : {
            status: "ok",
            data: {
              features: [
                { feature: "meeting_speech", runs_on: { local: true, name: "" } },
                { feature: "meeting_summary", runs_on: h.runsOn },
              ],
            },
          },
  },
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, fn: () => void) => {
    if (name === "ai-config-changed") h.changed.push(fn);
    return () => {
      h.changed = h.changed.filter((f) => f !== fn);
    };
  },
}));

let root: Root;
let host: HTMLElement;

beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({ lng: "en", resources: { en: { translation: en } } });
});
beforeEach(() => {
  Object.assign(h, { runsOn: { local: true, name: "" }, fail: false, changed: [] });
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

const show = async () => {
  await act(async () => root.render(<RunsOn feature="summary" />));
  await act(async () => {});
};

describe("where a meeting's work runs", () => {
  it("says this PC for the built-in or a loopback model", async () => {
    await show();
    expect(host.textContent).toBe("Summary: On this PC");
  });

  it("names the provider otherwise, and follows a change", async () => {
    await show();
    h.runsOn = { local: false, name: "OpenAI" };
    await act(async () => h.changed.forEach((f) => f()));
    await act(async () => {});
    expect(host.textContent).toBe("Summary: OpenAI");
  });

  it("claims nothing when the settings can't be read", async () => {
    h.fail = true;
    await show();
    expect(host.textContent).toBe("");
  });

  it("stops listening when it leaves", async () => {
    await show();
    await act(async () => root.render(<></>));
    expect(h.changed).toHaveLength(0);
  });
});

describe("where a stored meeting's work ran", () => {
  const say = async (node: ReactElement) => {
    await act(async () => root.render(node));
    return host.textContent;
  };

  it("says this PC when the core saved no service", async () => {
    expect(await say(<RanOn what="transcript" where={null} />)).toBe("Transcribed on this PC");
    expect(await say(<RanOn what="summary" where={undefined} />)).toBe("Summary written on this PC");
  });

  it("names the service it saved, kept apart from the sentence's direction", async () => {
    expect(await say(<RanOn what="transcript" where="Home server" />)).toBe("Transcribed by \u2068Home server\u2069");
    expect(await say(<RanOn what="summary" where="OpenAI" />)).toBe("Summary written by \u2068OpenAI\u2069");
  });
});
