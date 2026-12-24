// @vitest-environment happy-dom
// A fresh install ships no shortcut: the page says there are none and still offers a new one.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, test, vi } from "vitest";
import "@/i18n";
import en from "../i18n/locales/en/translation.json";

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@/bindings", () => ({
  commands: { agentShortcutsList: async () => ({ status: "ok", data: [] }) },
}));

import { Shortcuts } from "./Shortcuts";

test("with no shortcut the page says so and offers a new one", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const el = document.body.appendChild(document.createElement("div"));
  const root = createRoot(el);
  await act(async () => root.render(<Shortcuts />));
  await act(async () => new Promise((r) => setTimeout(r, 0)));
  expect(el.textContent).toContain(en.agent.shortcuts.emptyTitle);
  expect([...el.querySelectorAll("button")].map((b) => b.textContent?.trim())).toContain(en.agent.shortcuts.new);
  expect(el.querySelector("li")).toBeNull();
  act(() => root.unmount());
  el.remove();
});
