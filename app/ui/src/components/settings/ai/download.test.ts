// @vitest-environment node
// The download's commands go through the core's generated calls: the set is passed on, and a refusal
// reaches the panel as a failure, not as an answer.
import { beforeEach, describe, expect, it, vi } from "vitest";

const h = vi.hoisted(() => ({
  calls: [] as unknown[][],
  result: { status: "ok", data: null } as { status: "ok"; data: unknown } | { status: "error"; error: string },
  listener: undefined as ((e: { payload: unknown }) => void) | undefined,
  gone: false,
}));

vi.mock("@/bindings", () => {
  const command = (name: string) => async (...args: unknown[]) => {
    h.calls.push([name, ...args]);
    return h.result;
  };
  const commands = {
    modelsPlan: command("plan"),
    modelsDownloadStart: command("start"),
    modelsDownloadPause: command("pause"),
  };
  const modelsDownload = {
    listen: async (f: (e: { payload: unknown }) => void) => {
      h.listener = f;
      return () => {};
    },
  };
  return {
    get commands() {
      return h.gone ? {} : commands;
    },
    get events() {
      return h.gone ? {} : { modelsDownload };
    },
  };
});

import { downloadApi } from "./download";

beforeEach(() => {
  h.calls = [];
  h.result = { status: "ok", data: null };
  h.gone = false;
});

describe("The download's commands", () => {
  it("passes the set on and gives back the answer", async () => {
    h.result = { status: "ok", data: { set: "speech", left_bytes: 5 } };
    expect(await downloadApi.plan("speech")).toEqual({ set: "speech", left_bytes: 5 });
    h.result = { status: "ok", data: null };
    await downloadApi.start("agent");
    await downloadApi.pause();
    expect(h.calls).toEqual([["plan", "speech"], ["start", "agent"], ["pause"]]);
  });

  it.each([
    ["plan", () => downloadApi.plan("speech")],
    ["start", () => downloadApi.start("speech")],
    ["pause", () => downloadApi.pause()],
  ])("a refused %s is a failure with the core's reason", async (_, call) => {
    h.result = { status: "error", error: "another download is running" };
    await expect(call()).rejects.toThrow("another download is running");
  });

  // A window the core isn't behind: the panels catch a failed promise, not a thrown error.
  it("with no core there, each call fails as a promise", async () => {
    h.gone = true;
    const calls = [
      downloadApi.plan("speech"),
      downloadApi.start("speech"),
      downloadApi.pause(),
      downloadApi.onChanged(() => {}),
    ];
    for (const call of calls) await expect(call).rejects.toThrow(TypeError);
  });

  it("hands each report on as it is", async () => {
    const seen: unknown[] = [];
    await downloadApi.onChanged((d) => seen.push(d));
    h.listener!({ payload: { set: "full", state: "running" } });
    expect(seen).toEqual([{ set: "full", state: "running" }]);
  });
});
