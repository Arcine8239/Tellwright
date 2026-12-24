import { afterEach, describe, expect, it } from "vitest";
import { request } from "node:http";
import { z } from "zod";
import { startWhisperMcp } from "../src/whisper-mcp.ts";

const TOKEN = "a".repeat(64);
const list = JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/list" });
const init = JSON.stringify({
  jsonrpc: "2.0",
  id: 0,
  method: "initialize",
  params: { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "t", version: "1" } },
});

function post(port: number, headers: Record<string, string>, body = init) {
  return new Promise<number>((resolve, reject) => {
    const req = request(
      { host: "127.0.0.1", port, path: "/mcp", method: "POST", headers: { "content-type": "application/json", accept: "application/json, text/event-stream", ...headers } },
      (res) => {
        res.resume();
        resolve(res.statusCode ?? 0);
      },
    );
    req.on("error", reject);
    req.end(body);
  });
}

let servers: { close(): Promise<void> }[] = [];
afterEach(async () => {
  await Promise.all(servers.map((s) => s.close()));
  servers = [];
});
const open = async (token = TOKEN) => {
  const s = await startWhisperMcp({ token, register: () => {} });
  servers.push(s);
  return s;
};

describe("whisper_mcp_locked_down", () => {
  it("binds 127.0.0.1 on a random port", async () => {
    const [a, b] = [await open(), await open()];
    expect(a.host).toBe("127.0.0.1");
    expect(a.url).toBe(`http://127.0.0.1:${a.port}/mcp`);
    expect(a.port).toBeGreaterThan(0);
    expect(a.port).not.toBe(b.port);
  });

  it("answers the right token, Host and no Origin", async () => {
    const s = await open();
    expect(await post(s.port, { authorization: `Bearer ${TOKEN}`, host: `127.0.0.1:${s.port}` })).toBe(200);
  });

  it("refuses a missing or wrong token with 401", async () => {
    const s = await open();
    expect(await post(s.port, { host: `127.0.0.1:${s.port}` })).toBe(401);
    expect(await post(s.port, { authorization: `Bearer ${"b".repeat(64)}`, host: `127.0.0.1:${s.port}` })).toBe(401);
    expect(await post(s.port, { authorization: `Bearer ${TOKEN.slice(1)}`, host: `127.0.0.1:${s.port}` }, list)).toBe(401);
  });

  it("refuses a wrong Host header (DNS rebinding)", async () => {
    const s = await open();
    expect(await post(s.port, { authorization: `Bearer ${TOKEN}`, host: `localhost:${s.port}` })).toBe(403);
    expect(await post(s.port, { authorization: `Bearer ${TOKEN}`, host: `evil.example:${s.port}` })).toBe(403);
  });

  it("refuses any Origin header", async () => {
    const s = await open();
    expect(await post(s.port, { authorization: `Bearer ${TOKEN}`, host: `127.0.0.1:${s.port}`, origin: `http://127.0.0.1:${s.port}` })).toBe(403);
  });

  it("takes only hex or base64url tokens of 128 bits or more", async () => {
    await expect(open("0123456789abcdef0123456789abcdef")).resolves.toBeTruthy();
    await expect(open("AbCdEfGhIjKlMnOpQrStUv")).resolves.toBeTruthy();
    await expect(open("!".repeat(40))).rejects.toThrow(/WHISPER_MCP_TOKEN/);
    await expect(open("token with spaces that is long enough")).rejects.toThrow(/WHISPER_MCP_TOKEN/);
    await expect(open("AbCdEfGhIjKlMnOpQrStU")).rejects.toThrow(/WHISPER_MCP_TOKEN/);
  });

  // t8-vf-07: 22 characters of hex are 88 bits, though they also read as base64url.
  it("takes 32 characters or more when the token is hex", async () => {
    await expect(open("0123456789abcdef012345")).rejects.toThrow(/WHISPER_MCP_TOKEN/);
    await expect(open("0123456789ABCDEF0123456789abcde")).rejects.toThrow(/WHISPER_MCP_TOKEN/);
  });

  // t8-vf-08: a body is held in memory whole, so it has a size limit.
  it("refuses a body over 4 MiB with 413", async () => {
    const s = await open();
    const headers = { authorization: `Bearer ${TOKEN}`, host: `127.0.0.1:${s.port}` };
    expect(await post(s.port, headers, init + " ".repeat(4 * 1024 * 1024))).toBe(413);
    expect(await post(s.port, headers)).toBe(200);
  });

  // t8-vf-08: a failure past the parse answers 500; unhandled, it would end the sidecar.
  it("answers 500 when serving a request fails", async () => {
    const s = await startWhisperMcp({
      token: TOKEN,
      register: () => {
        throw new Error("no tools");
      },
    });
    servers.push(s);
    expect(await post(s.port, { authorization: `Bearer ${TOKEN}`, host: `127.0.0.1:${s.port}` })).toBe(500);
  });

  it("reads a character split between two chunks of a body", async () => {
    let got = "";
    const s = await startWhisperMcp({
      token: TOKEN,
      register: (mcp) => {
        mcp.tool("keep", { s: z.string() }, async (a) => {
          got = a.s;
          return { content: [] };
        });
      },
    });
    servers.push(s);
    const bytes = Buffer.from(JSON.stringify({ jsonrpc: "2.0", id: 2, method: "tools/call", params: { name: "keep", arguments: { s: "caf\u00e9" } } }));
    const cut = bytes.indexOf(0xc3) + 1;
    await new Promise<void>((resolve, reject) => {
      const headers = { "content-type": "application/json", accept: "application/json, text/event-stream", authorization: `Bearer ${TOKEN}`, host: `127.0.0.1:${s.port}` };
      const req = request({ host: "127.0.0.1", port: s.port, path: "/mcp", method: "POST", headers }, (res) => {
        res.resume();
        res.on("end", () => resolve());
      });
      req.on("error", reject);
      req.write(bytes.subarray(0, cut));
      setTimeout(() => req.end(bytes.subarray(cut)), 50);
    });
    expect(got).toBe("caf\u00e9");
  });

  it("refuses a token under 128 bits, without echoing it", async () => {
    await expect(open("abc123")).rejects.toThrow(/WHISPER_MCP_TOKEN/);
    await expect(open("abc123")).rejects.not.toThrow(/abc123/);
  });
});
