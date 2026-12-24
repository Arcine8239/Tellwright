// @vitest-environment happy-dom
// vb-bl-cardbidi-L1: right-to-left text on an approval card is isolated, so the numbers and words around
// it stay where they were written. (happy-dom draws nothing: these check what the browser is told.)
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeAll, describe, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "../i18n/locales/en/translation.json";

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: async () => null }));
vi.mock("@/bindings", () => ({
  commands: new Proxy({}, { get: () => async () => ({ status: "ok", data: null }) }),
  events: { agent: { listen: async () => () => {} } },
}));
vi.mock("./agentKey", () => ({ useAgentKey: () => null }));

import type { AgentJobs, RequestRow } from "@/bindings";
import { Request } from "./Panel";
import { Isolated } from "./Isolated";
import { ScriptLine } from "./RequestScript";
import { TargetLine } from "./RequestTarget";
import { Jobs } from "./Jobs";
import { readScript, readTarget } from "./target";

// Hebrew "David" and "pay now", and Arabic "send", written as codes.
const DAVID = "דוד";
const PAY_NOW = "שלם עכשיו";
const SEND = "أرسل";

const render = (node: React.ReactElement) => {
  const el = document.createElement("div");
  el.innerHTML = renderToStaticMarkup(node);
  return el;
};
const isolates = (el: Element) => [...el.querySelectorAll("bdi")].map((b) => b.textContent);

describe("Isolated", () => {
  test("a quoted value is isolated inside its quotes", () => {
    const text = `["${DAVID}",500,"${PAY_NOW}"]`;
    const el = render(<Isolated text={text} />);
    expect(isolates(el)).toEqual([DAVID, PAY_NOW]);
    expect(el.textContent).toBe(text);
  });

  test("right-to-left words outside quotes are isolated, their numbers left outside", () => {
    const text = `Send ${PAY_NOW} 500 to ${SEND}: 20`;
    const el = render(<Isolated text={text} />);
    expect(isolates(el)).toEqual([PAY_NOW, SEND]);
    expect(el.textContent).toBe(text);
  });

  test("an escaped quote doesn't end a value, and other values stay plain", () => {
    const text = `{"to":"Sam","note":"\\"${DAVID}\\" 5"}`;
    const el = render(<Isolated text={text} />);
    expect(isolates(el)).toEqual([`\\"${DAVID}\\" 5`]);
    expect(el.textContent).toBe(text);
  });

  test("a script card's code is isolated too", () => {
    const script = readScript({ tool: "mcp__browseros__evaluate", code: `pay("${DAVID}", 500)`, page: null })!;
    expect(isolates(render(<ScriptLine script={script} />))).toEqual([DAVID]);
  });
});

describe("d242: every card field the page or the job writes is isolated", () => {
  beforeAll(async () => {
    await import("@/i18n");
  });

  const target = (element: unknown, url: string) =>
    render(<TargetLine target={readTarget({ tool: "click", element, page: { title: `${DAVID} 20`, url } })!} />);

  test("the element's role and name, and the page's host and title", () => {
    const el = target({ role: DAVID, name: `${PAY_NOW} 500` }, "https://shop.example.com/7");
    expect(isolates(el)).toEqual([`(${DAVID})`, "shop.example.com"]);
    expect([...el.querySelectorAll('[dir="auto"]')].map((n) => n.textContent)).toEqual([`\u2018${PAY_NOW} 500\u2019`, `${DAVID} 20`]);
  });

  test("an unnamed element's role", () => {
    expect(isolates(target({ role: DAVID }, ""))).toEqual([`an unnamed ${DAVID}`]);
  });

  test("the effect in a job's waiting line, hidden controls removed", async () => {
    const el = document.createElement("div");
    const root = createRoot(el);
    const ask = { id: "r1", job: "j1", tool: "mcp__whisper__write_note", summary: `${PAY_NOW} 500 \u202eto`, created_at: "2026-12-09T09:00:00Z" };
    const jobs = { schedules: [], jobs: [], spent_usd: 0, missed: [], spent_today_usd: 0, spend_cap_usd: 5 } as unknown as AgentJobs;
    await act(async () =>
      root.render(
        <Jobs jobs={jobs} requests={[ask as unknown as RequestRow]} log={[]} failed={{}} onRetry={() => {}} renderAsk={() => null} stepTick={null} open={null} onOpen={() => {}} />,
      ),
    );
    const line = el.querySelector(".aj-row__waiting")!;
    expect(line.textContent).toBe(`Waiting for you: ${PAY_NOW} 500 to`);
    expect(isolates(line)).toEqual([`${PAY_NOW} 500 to`, PAY_NOW]);
    act(() => root.unmount());
  });
});

describe("the approval card", () => {
  let root: Root;
  let el: HTMLDivElement;
  beforeAll(async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    await i18n.use(initReactI18next).init({
      resources: { en: { translation: en } },
      lng: "en",
      interpolation: { escapeValue: false },
      react: { useSuspense: false },
    });
  });
  afterEach(() => {
    act(() => root.unmount());
    el.remove();
  });

  test("its summary and detail are left to right, with right-to-left values isolated", async () => {
    const row = {
      id: "r1",
      tool: "mcp__whisper__write_note",
      summary: `${PAY_NOW} 500: write the note "${DAVID}"`,
      detail: JSON.stringify({ title: DAVID, text: "500" }),
      created_at: "2026-12-09T09:00:00Z",
      stale: false,
      rule: null,
    } as unknown as RequestRow;
    el = document.createElement("div");
    document.body.append(el);
    root = createRoot(el);
    await act(async () => root.render(<Request row={row} wake={null} onDecided={() => {}} />));
    const summary = el.querySelector(".agent-request__summary")!;
    expect(summary.getAttribute("dir")).toBe("ltr");
    expect(isolates(summary)).toEqual([PAY_NOW, DAVID]);
    expect(el.querySelector(".agent-chip")!.getAttribute("dir")).toBe("auto");
    const detail = el.querySelector(".agent-request__detail")!;
    expect(detail.getAttribute("dir")).toBe("ltr");
    expect(isolates(detail)).toEqual([DAVID]);
  });
});
