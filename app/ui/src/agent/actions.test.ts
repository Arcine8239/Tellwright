// B4b: the action wheel's commands never reject. A command whose IPC call throws (the core gone, a
// broken channel) resolves to { ok: false } with the error, so the wheel shows its failure line
// instead of an unhandled rejection and a wheel that seems to do nothing.
import { beforeEach, describe, expect, test, vi } from "vitest";

const h = vi.hoisted(() => ({ impl: {} as Record<string, (...a: unknown[]) => unknown> }));

vi.mock("@/bindings", () => ({
  commands: new Proxy(
    {},
    { get: (_t, name: string) => h.impl[name] ?? (async () => ({ status: "ok", data: null })) },
  ),
}));
vi.mock("@tauri-apps/api/event", () => ({ emit: async () => {} }));
vi.mock("./state", () => ({ OPEN_PANEL_EVENT: "agent://open-panel" }));

import { newNote, openPanel, startMeetingNotes, startTimer } from "./actions";

const broken = async () => {
  throw new Error("ipc down");
};

beforeEach(() => {
  h.impl = {};
});

describe("a command whose call throws", () => {
  test("starting meeting notes resolves to a failure, never rejects", async () => {
    h.impl.meetingStart = broken;
    await expect(startMeetingNotes()).resolves.toEqual({ ok: false, error: "Error: ipc down" });
  });

  test("the other actions already do the same", async () => {
    h.impl.showMainWindowCommand = broken;
    h.impl.agentDashboardGet = broken;
    for (const run of [openPanel, newNote, () => startTimer(5, "Tea")]) {
      await expect(run()).resolves.toEqual({ ok: false, error: "Error: ipc down" });
    }
  });
});

describe("a command that answers", () => {
  test("meeting notes: ok, or the core's error", async () => {
    h.impl.meetingStart = async () => ({ status: "ok", data: null });
    await expect(startMeetingNotes()).resolves.toEqual({ ok: true });
    h.impl.meetingStart = async () => ({ status: "error", error: "mic busy" });
    await expect(startMeetingNotes()).resolves.toEqual({ ok: false, error: "mic busy" });
  });
});
