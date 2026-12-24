import { beforeEach, expect, test, vi } from "vitest";

type Handler = (e: { payload: unknown }) => void;
const h = vi.hoisted(() => ({ handlers: new Map<string, Handler>() }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, fn: Handler) => {
    h.handlers.set(name, fn);
    return () => h.handlers.delete(name);
  },
}));
vi.mock("@/bindings", () => ({ commands: {}, events: {} }));

import { listenOverlay, OVERLAY_EVENT } from "./useFirstRunBackend";

beforeEach(() => h.handlers.clear());

// D1-FLOW: first run follows a dictation through the overlay event (Component Library's practice box).
test("listenOverlay passes each overlay event with a string type, and drops anything else", async () => {
  const got: unknown[] = [];
  const off = await listenOverlay((e) => got.push(e));
  expect(OVERLAY_EVENT).toBe("overlay");
  const fire = h.handlers.get("overlay")!;
  fire({ payload: { type: "Show", placement: "none", rect: null } });
  fire({ payload: { type: "Inserted", via: "clipboard" } });
  fire({ payload: { type: "Error", message: "mic_missing" } });
  fire({ payload: null });
  fire({ payload: "Show" });
  fire({ payload: { via: "pasted" } });
  fire({ payload: { type: 3 } });
  expect(got).toEqual([
    { type: "Show", placement: "none", rect: null },
    { type: "Inserted", via: "clipboard" },
    { type: "Error", message: "mic_missing" },
  ]);
  off();
  expect(h.handlers.has("overlay")).toBe(false);
});
