// whisper_mcp_locked_down: the token check is a constant-time compare of equal-length digests, whatever was sent.
import { afterEach, describe, expect, it, vi } from "vitest";
import { request } from "node:http";

const calls: [Buffer, Buffer][] = [];
vi.mock("node:crypto", async (orig) => {
  const real = await orig<typeof import("node:crypto")>();
  return {
    ...real,
    timingSafeEqual: (a: Buffer, b: Buffer) => {
      calls.push([a, b]);
      return real.timingSafeEqual(a, b);
    },
  };
});
const { startWhisperMcp } = await import("../src/whisper-mcp.ts");

const TOKEN = "b".repeat(64);
const post = (port: number, authorization?: string) =>
  new Promise<number>((resolve, reject) => {
    const headers: Record<string, string> = { "content-type": "application/json", accept: "application/json, text/event-stream" };
    if (authorization !== undefined) headers.authorization = authorization;
    const req = request({ host: "127.0.0.1", port, path: "/mcp", method: "POST", headers }, (res) => {
      res.resume();
      resolve(res.statusCode ?? 0);
    });
    req.on("error", reject);
    req.end(JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/list" }));
  });

let close: (() => Promise<void>) | undefined;
afterEach(async () => {
  await close?.();
  close = undefined;
  calls.length = 0;
});

describe("whisper_mcp_locked_down (constant-time compare)", () => {
  it.each([
    ["missing", undefined],
    ["empty", ""],
    ["one character", "x"],
    ["a near miss", `Bearer ${TOKEN.slice(0, -1)}c`],
    ["too long", `Bearer ${TOKEN}${TOKEN}`],
    ["the bare token", TOKEN],
  ])("%s: 401 after one timingSafeEqual on two 32-byte digests", async (_name, auth) => {
    const s = await startWhisperMcp({ token: TOKEN, register: () => {} });
    close = s.close;
    expect(await post(s.port, auth)).toBe(401);
    expect(calls).toHaveLength(1);
    expect(calls[0].map((b) => b.length)).toEqual([32, 32]);
  });

  it("the right token passes the same compare", async () => {
    const s = await startWhisperMcp({ token: TOKEN, register: () => {} });
    close = s.close;
    expect(await post(s.port, `Bearer ${TOKEN}`)).not.toBe(401);
    expect(calls).toHaveLength(1);
  });
});
