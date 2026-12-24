// @vitest-environment happy-dom
// cl-hunt3-M2: an unanswered Save shows under Jobs too. There it drew as the generic card, with only the
// summary: Allow was live with no word of a folder that syncs, formula cells or a file being replaced.
// It is the Save card there as well.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "../i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({ decide: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: async () => null }));
vi.mock("@/bindings", () => ({
  commands: new Proxy({}, { get: (_t, name) => (name === "agentRequestDecide" ? h.decide : async () => ({ status: "ok", data: null })) }),
  events: { agent: { listen: async () => () => {} } },
}));
vi.mock("./agentKey", () => ({ useAgentKey: () => null }));

import type { RequestRow } from "@/bindings";
import { Request } from "./Panel";

const PATH = "C:\\Users\\Sam\\OneDrive\\laptops.csv";
const SAVE = {
  id: "s1",
  job: "j1",
  tool: "save_table",
  summary: `Save table 1 as a CSV file: ${PATH} (3 rows, 120 bytes)`,
  created_at: "2026-12-24T09:00:00Z",
  stale: false,
  rule: null,
  save: { kind: "csv", path: PATH, rows: 3, columns: 2, bytes: 120, guarded_cells: 1, replaces: true, synced: true },
} as unknown as RequestRow;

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
const onDecided = vi.fn();
beforeEach(() => {
  h.decide.mockReset().mockResolvedValue({ status: "ok", data: null });
  onDecided.mockReset();
  el = document.createElement("div");
  document.body.append(el);
  root = createRoot(el);
});
afterEach(() => {
  act(() => root.unmount());
  el.remove();
});

const show = (row: RequestRow = SAVE) => act(async () => root.render(<Request row={row} wake={null} onDecided={onDecided} />));
const button = (text: string) => [...el.querySelectorAll("button")].find((b) => b.textContent?.trim() === text) as HTMLButtonElement | undefined;
const click = (text: string) => act(async () => button(text)!.click());

describe("a Save request under Jobs", () => {
  it("is the Save card, with its warnings and no tool name", async () => {
    await show();
    expect(el.querySelector("h3")?.textContent).toBe("Save this table as a CSV file?");
    expect(el.querySelector(".cs-path")?.textContent).toBe(PATH);
    expect(el.textContent).toContain("This folder syncs to the cloud, so the file will be uploaded.");
    expect(el.textContent).toContain("1 cell starts with");
    expect(el.textContent).toContain("A file with this name is already there. Saving replaces it.");
    expect(el.textContent).not.toContain("save_table");
  });

  it("is still the job's ask, the one 'Waiting for you below' focuses", async () => {
    await show();
    const li = el.querySelector("li.agent-request") as HTMLElement;
    expect(li.getAttribute("data-testid")).toBe("request-s1");
    expect(li.tabIndex).toBe(-1);
    expect(li.querySelector('[role="group"]')).not.toBeNull();
  });

  it("Save file answers yes once, and the ask is done", async () => {
    await show();
    expect(h.decide).not.toHaveBeenCalled();
    await click("Save file");
    expect(h.decide.mock.calls).toEqual([["s1", true]]);
    expect(onDecided.mock.calls).toEqual([["s1"]]);
  });

  it("Cancel answers no", async () => {
    await show();
    await click("Cancel");
    expect(h.decide.mock.calls).toEqual([["s1", false]]);
    expect(onDecided.mock.calls).toEqual([["s1"]]);
  });

  it("while it saves, the yes can't be sent twice", async () => {
    h.decide.mockReturnValue(new Promise(() => {}));
    await show();
    await click("Save file");
    const saving = button("Saving…") ?? [...el.querySelectorAll("button")].find((b) => b.getAttribute("aria-busy") === "true");
    expect(saving?.getAttribute("aria-busy")).toBe("true");
    await act(async () => saving!.click());
    expect(h.decide).toHaveBeenCalledTimes(1);
    expect(button("Cancel")!.disabled).toBe(true);
  });

  it("a write that fails says why, offers no second yes, and Close takes the card away", async () => {
    h.decide.mockResolvedValue({ status: "error", error: "The file wasn't saved: Access is denied." });
    await show();
    await click("Save file");
    expect(el.querySelector('[role="alert"]')?.textContent).toBe("The file wasn't saved: Access is denied.");
    expect(button("Save file")).toBeUndefined();
    expect(onDecided).not.toHaveBeenCalled();
    await click("Close");
    expect(onDecided.mock.calls).toEqual([["s1"]]);
  });

  it("a command that throws is said too", async () => {
    h.decide.mockRejectedValue(new Error("ipc down"));
    await show();
    await click("Save file");
    expect(el.querySelector('[role="alert"]')?.textContent).toContain("ipc down");
  });

  it("any other request keeps its own card", async () => {
    await show({ ...SAVE, tool: "mcp__whisper__write_note", save: null } as unknown as RequestRow);
    expect(el.querySelector("h3")?.textContent ?? "").not.toContain("Save this table");
    expect(el.querySelector(".agent-request__summary")).not.toBeNull();
  });
});
