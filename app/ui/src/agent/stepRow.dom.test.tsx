// @vitest-environment happy-dom
// CL-DES (design pass 17, fixed by Dict FE in 68c9400c, untested until now): a job step with nothing
// more to show has no fold chevron. Only a step with its input or full result unfolds; a one-line
// result is just that line.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "../i18n/locales/en/translation.json";
import type { JobStep } from "./jobModel";

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@/bindings", () => ({
  commands: new Proxy({}, { get: () => async () => ({ status: "ok", data: null }) }),
  events: { agent: { listen: async () => () => {} } },
}));

import { StepRow } from "./Jobs";

beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({
    resources: { en: { translation: en } },
    lng: "en",
    interpolation: { escapeValue: false },
    react: { useSuspense: false },
  });
});

let root: Root;
let el: HTMLDivElement;
beforeEach(() => {
  el = document.createElement("div");
  document.body.append(el);
  root = createRoot(el);
});
afterEach(() => {
  act(() => root.unmount());
  el.remove();
});

const step = (over: Partial<JobStep>): JobStep => ({
  seq: 1,
  at: "2026-12-05T04:00:00Z",
  kind: "tool",
  model: null,
  title: "Read the page",
  input: null,
  result_summary: null,
  result_full: null,
  thinking: null,
  status: "ok",
  duration_ms: 120,
  input_tokens: 0,
  output_tokens: 0,
  cost_usd: 0,
  decided: null,
  answered_by: null,
  answered_at: null,
  ...over,
});

const show = (s: JobStep) =>
  act(() =>
    root.render(
      <ol>
        <StepRow step={s} all={false} />
      </ol>,
    ),
  );

describe("A step with nothing under it has no chevron (design pass 17)", () => {
  it("a one-line result is plain text: no fold button, no chevron", () => {
    show(step({ result_summary: "Found 3 links." }));
    expect(el.querySelector(".aj-fold")).toBeNull();
    expect(el.querySelector(".aj-fold__chev")).toBeNull();
    expect(el.querySelector(".aj-step__result")?.textContent).toBe("Found 3 links.");
  });

  it("a step with no result at all shows no chevron either", () => {
    show(step({}));
    expect(el.querySelector(".aj-fold__chev")).toBeNull();
  });

  it("a step with its full result folds, with the chevron", () => {
    show(step({ result_summary: "Found 3 links.", result_full: "a\nb\nc" }));
    const fold = el.querySelector<HTMLButtonElement>("button.aj-fold");
    expect(fold?.getAttribute("aria-expanded")).toBe("false");
    expect(fold?.querySelector(".aj-fold__chev")).not.toBeNull();
  });

  it("a step with its input folds, with the chevron", () => {
    show(step({ input: '{"url":"https://example.com"}' }));
    expect(el.querySelector("button.aj-fold .aj-fold__chev")).not.toBeNull();
  });
});

describe("A step the agent took on its own says why (d326)", () => {
  const why = (rule: string) => {
    show(step({ decided: { auto: true, rule } }));
    return el.querySelector(".aj-why")?.textContent;
  };

  it("a Dashboard change has its own line", () => {
    expect(why("dashboard")).toBe(en.agent.jobs.auto.dashboard);
  });

  it("Tellwright's other tools keep theirs", () => {
    expect(why("whisper")).toBe(en.agent.jobs.auto.whisper);
  });
});
