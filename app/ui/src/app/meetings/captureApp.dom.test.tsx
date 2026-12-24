// @vitest-environment happy-dom
// d264 zoom-5 (CL 1.5): a meeting that recorded a call app's own audio says so as a plain hint with an icon,
// never as a warning; the browser's hint and the all-but-Whisper warning are as they were.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";
import type { CaptureSource } from "@/bindings";
import { CaptureNotices } from "./CaptureNotices";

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

const show = (capture: string, live: boolean, app: string | null = "Zoom") =>
  act(() =>
    root.render(
      <CaptureNotices capture={capture as CaptureSource} app={app} echoCancelled mic callSilent={false} live={live} />,
    ),
  );

test("a live Zoom meeting says it records Zoom's audio only, as a hint and not a warning", () => {
  show("app", true);
  const hint = host.querySelector('[data-testid="capture-source"]')!;
  expect(hint.textContent?.trim()).toBe("Recording Zoom's audio only.");
  expect(hint.className).toContain("w-hint");
  expect(hint.querySelector("svg")).not.toBeNull();
  expect(host.querySelector('[role="alert"]')).toBeNull();
});

test("a finished Zoom meeting says it in the past tense", () => {
  show("app", false);
  expect(host.querySelector('[data-testid="capture-source"]')!.textContent?.trim()).toBe("Recorded Zoom's audio only.");
});

test("the browser's hint and the everything-but-Tellwright warning are as they were", () => {
  show("browser", true, "Chrome");
  expect(host.querySelector('[data-testid="capture-source"]')!.textContent).toContain("Chrome (all tabs)");
  show("all_but_whisper", true);
  expect(host.querySelector('[data-testid="capture-source"]')).toBeNull();
  expect(host.textContent).toContain("except Tellwright");
});
