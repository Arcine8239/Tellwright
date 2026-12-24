// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";
import { Timeline } from "./Timeline";

let root: Root;
let host: HTMLElement;

beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({ lng: "en", resources: { en: { translation: en } } });
});
beforeEach(() => {
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

const key = (el: Element, k: string) =>
  act(() => {
    el.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true }));
  });

describe("the timeline", () => {
  it("is a slider that moves span by span, says who and when, and seeks on Enter", () => {
    const sought: number[] = [];
    act(() =>
      root.render(
        <Timeline
          spans={[
            { from: 0, to: 20_000, voice: 0 },
            { from: 65_000, to: 90_000, voice: 1 },
          ]}
          flags={[30_000]}
          lengthMs={120_000}
          names={["Alex", "Priya"]}
          onSeek={(ms) => sought.push(ms)}
        />,
      ),
    );
    const slider = host.querySelector('[role="slider"]')!;
    expect(slider.getAttribute("aria-label")).toBe(en.meetings.timeline.label);
    expect(slider.getAttribute("aria-valuetext")).toContain("Alex");
    key(slider, "ArrowRight");
    expect(slider.getAttribute("aria-valuetext")).toContain("1:05");
    expect(slider.getAttribute("aria-valuetext")).toContain("Priya");
    key(slider, "Enter");
    expect(sought).toEqual([65_000]);
    key(slider, "ArrowRight");
    expect(slider.getAttribute("aria-valuenow")).toBe("65");
    key(slider, "Home");
    expect(slider.getAttribute("aria-valuenow")).toBe("0");
  });
});
