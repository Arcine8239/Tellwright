// @vitest-environment happy-dom
// #16 O6: when the agent can't be reached, the status line says so in plain
// words. The core's reason ("sidecar not running", "database: ...") is for the logs, not the page.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "../i18n/locales/en/translation.json";

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@/bindings", () => ({
  commands: new Proxy({}, { get: () => async () => ({ status: "ok", data: null }) }),
  events: { agent: { listen: async () => () => {} } },
}));

import { Status } from "./Panel";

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

const line = () => el.querySelector('[data-testid="agent-status"]')?.textContent ?? "";

test.each(["sidecar not running", "database: unable to open database file", "Error: IPC timed out"])(
  "unreachable says so in plain words, without the core's reason (%s)",
  async (detail) => {
    await act(async () =>
      root.render(
        <Status agent={{ state: "error", badge: 0, detail, unreachable: true }} onRetry={() => {}} jobsNeedYou={null} />,
      ),
    );
    expect(line()).toContain("Can't reach the agent.");
    expect(line()).toContain("restart Tellwright");
    expect(line()).not.toContain(detail);
    expect(line()).not.toContain("sidecar");
    // Still offers to try again.
    expect(el.querySelector("button")?.textContent).toBe(en.agent.load.retry);
  },
);

test("an agent error still shows the agent's own words", async () => {
  const detail = "BrowserOS isn't reachable. Open BrowserOS, then turn work mode off and on again.";
  await act(async () =>
    root.render(<Status agent={{ state: "error", badge: 0, detail }} onRetry={() => {}} jobsNeedYou={null} />),
  );
  expect(line()).toContain(detail);
});

// Overhaul "One line": the state's mark is the line, moving only while the agent works.
test("the status line moves only while busy, and breaks on trouble", async () => {
  for (const [state, want] of [["busy", "thinking"], ["idle", "idle"], ["waiting", "idle"], ["off", "idle"], ["error", "error"]] as const) {
    await act(async () => root.render(<Status agent={{ state, badge: 0, detail: null }} onRetry={() => {}} jobsNeedYou={null} />));
    expect(el.querySelector(".w-line")?.getAttribute("data-state"), state).toBe(want);
  }
});

// While the agent's program is missing, its Download is the page's loudest button.
test.each([
  [false, "w-btn--primary"],
  [true, "w-btn--secondary"],
])("Turn on work mode, quiet %s, is %s", async (quiet, kind) => {
  await act(async () =>
    root.render(<Status agent={{ state: "off", badge: 0, detail: null }} onRetry={() => {}} jobsNeedYou={null} quiet={quiet} />),
  );
  expect(el.querySelector("button")?.className).toContain(kind);
});
