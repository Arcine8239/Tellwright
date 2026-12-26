// The host's side of the block contract: Retry re-runs a failed job by its id (never block text),
// and refreshing a block asks the agent about that block by id.
import { beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.fn(async () => null);
const agentJobSend = vi.fn(async () => ({ status: "ok", data: null }));
const agentBlockJobSend = vi.fn(async () => ({ status: "ok", data: null }));
const blockImageLoad = vi.fn(async (_url: string) => ({ status: "ok", data: "data:image/png;base64,AAAA" }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@/bindings", () => ({ commands: { agentJobSend, agentBlockJobSend, blockImageLoad, agentDashboardGet: vi.fn(), agentDashboardApply: vi.fn() } }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn(async () => {}), revealItemInDir: vi.fn(async () => {}) }));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: vi.fn(async () => {}) }));
vi.mock("@tauri-apps/api/webviewWindow", () => ({ WebviewWindow: { getByLabel: vi.fn(async () => null) } }));

const { retryJob, refreshBlock, hostActions } = await import("./host");

beforeEach(() => {
  invoke.mockClear();
  agentJobSend.mockClear();
  agentBlockJobSend.mockClear();
});

describe("host actions report their outcome", () => {
  it("true when the IPC worked, false when it threw or returned an error", async () => {
    expect(await hostActions.sendJob("hi")).toBe(true);
    agentBlockJobSend.mockResolvedValueOnce({ status: "error", error: "work mode off" } as never);
    expect(await hostActions.sendJob("hi")).toBe(false);
    invoke.mockRejectedValueOnce(new Error("no such job"));
    expect(await retryJob(1, "j1")).toBe(false);
  });
  it("refuses anything but http(s) links", async () => {
    expect(await hostActions.openUrl("file:///c:/x")).toBe(false);
    expect(await hostActions.openUrl("https://example.com")).toBe(true);
  });
});

describe("a picture the user asked for", () => {
  it("comes from the core as data; a refusal or a failed call gives nothing", async () => {
    expect(await hostActions.loadImage!("https://example.com/a.png")).toBe("data:image/png;base64,AAAA");
    expect(blockImageLoad).toHaveBeenLastCalledWith("https://example.com/a.png");
    blockImageLoad.mockResolvedValueOnce({ status: "error", error: "bad_url" } as never);
    expect(await hostActions.loadImage!("https://localhost/a.png")).toBeUndefined();
    blockImageLoad.mockRejectedValueOnce(new Error("gone"));
    expect(await hostActions.loadImage!("https://example.com/a.png")).toBeUndefined();
  });
});

describe("host actions", () => {
  it("retryJob asks the core to re-run that block's failed job (agent_job_retry with the block id)", () => {
    retryJob(15, "j17");
    expect(invoke).toHaveBeenCalledWith("agent_job_retry", { blockId: 15, jobId: "j17" });
    expect(agentJobSend).not.toHaveBeenCalled();
  });
  it("refreshBlock asks the agent about that block by its id, with no text from the block", () => {
    refreshBlock(42);
    expect(agentBlockJobSend).toHaveBeenCalledTimes(1);
    const text = (agentBlockJobSend.mock.calls[0] as unknown[])[0] as string;
    expect(text).toContain("42");
  });
  it("a block's jobs are never sent as words the user typed", async () => {
    await hostActions.sendJob("check the price list");
    await refreshBlock(7);
    expect(agentBlockJobSend).toHaveBeenCalledWith("check the price list");
    expect(agentJobSend).not.toHaveBeenCalled();
  });
});
