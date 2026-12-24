// chat-5 adapter, the calls: Agent AI's chat commands (chat-0) through their generated bindings,
// arguments in the commands' own order; a thrown error is a result, never a rejection.
import { beforeEach, describe, expect, it, vi } from "vitest";

const bindings: Record<string, ReturnType<typeof vi.fn>> = {};
vi.mock("@/bindings", () => ({ commands: new Proxy({}, { get: (_t, k: string) => bindings[k] }) }));

import { chatSend, requestDecide, saveTable, threadDelete, threadGet, threadRename, threadUndelete, threadsList } from "./chatApi";

const ok = (data: unknown) => vi.fn().mockResolvedValue({ status: "ok", data });
beforeEach(() => {
  for (const k of Object.keys(bindings)) delete bindings[k];
});

describe("the chat commands", () => {
  it("send: a new chat is thread null, and the binding's result comes back as it is", async () => {
    bindings.agentChatSend = ok({ thread: "t1", job: "j1" });
    const r = await chatSend(null, "hello");
    expect(bindings.agentChatSend).toHaveBeenCalledWith(null, "hello");
    expect(r).toEqual({ status: "ok", data: { thread: "t1", job: "j1" } });
  });

  it("list, get, rename, delete, undelete", async () => {
    for (const k of ["agentThreadsList", "agentThreadGet", "agentThreadRename", "agentThreadDelete", "agentThreadUndelete"]) bindings[k] = ok(null);
    await threadsList();
    expect(bindings.agentThreadsList).toHaveBeenCalledWith();
    await threadGet("t1");
    expect(bindings.agentThreadGet).toHaveBeenCalledWith("t1");
    await threadRename("t1", "New name");
    expect(bindings.agentThreadRename).toHaveBeenCalledWith("t1", "New name");
    await threadDelete("t1");
    expect(bindings.agentThreadDelete).toHaveBeenCalledWith("t1");
    await threadUndelete("t1");
    expect(bindings.agentThreadUndelete).toHaveBeenCalledWith("t1");
  });

  it("save a table: which job, which table of its answer, and what kind", async () => {
    bindings.agentSaveTable = ok({ request: "req-1" });
    const r = await saveTable("j1", 2, "csv");
    expect(bindings.agentSaveTable).toHaveBeenCalledWith("j1", 2, "csv", null);
    await saveTable("j1", 0, "note", [1, 0]);
    expect(bindings.agentSaveTable).toHaveBeenCalledWith("j1", 0, "note", [1, 0]);
    expect(r).toEqual({ status: "ok", data: { request: "req-1" } });
  });

  it("the answer to a Save card: the request and yes or no", async () => {
    bindings.agentRequestDecide = ok(null);
    await requestDecide("s1", true);
    expect(bindings.agentRequestDecide).toHaveBeenCalledWith("s1", true);
  });

  it("an error result from the binding stays an error result", async () => {
    bindings.agentThreadDelete = vi.fn().mockResolvedValue({ status: "error", error: "no such chat" });
    expect(await threadDelete("t1")).toEqual({ status: "error", error: "no such chat" });
  });

  it("a command that throws is an error result carrying its words", async () => {
    bindings.agentThreadsList = vi.fn().mockRejectedValue("chat isn't built yet");
    expect(await threadsList()).toEqual({ status: "error", error: "chat isn't built yet" });
  });
});
