// Hosts the "whisper" MCP server on loopback for the SDK's Claude Code child.
// It can't be in-process: on SDK 0.3.332 an in-process server can't resume a deferred call (tool_deferred_unavailable).
import { createServer, type IncomingMessage } from "node:http";
import type { AddressInfo } from "node:net";
import { createHash, timingSafeEqual } from "node:crypto";
import { McpServer } from "@modelcontextprotocol/sdk/server/mcp.js";
import { StreamableHTTPServerTransport } from "@modelcontextprotocol/sdk/server/streamableHttp.js";

const HOST = "127.0.0.1";
const digest = (s: string) => createHash("sha256").update(s).digest();

// A tool call is one model turn's output, far under this.
const MAX_BODY = 4 * 1024 * 1024;

// The request's body, or undefined when it is over MAX_BODY (the rest is read and dropped).
const body = (req: IncomingMessage) =>
  new Promise<string | undefined>((resolve, reject) => {
    const chunks: Buffer[] = [];
    let size = 0;
    req.on("data", (c: Buffer) => {
      size += c.length;
      if (size <= MAX_BODY) chunks.push(c);
    });
    // Decoded once, so a character split between chunks stays whole.
    req.on("end", () => resolve(size <= MAX_BODY ? Buffer.concat(chunks).toString("utf8") : undefined));
    req.on("error", reject);
  });

export async function startWhisperMcp(o: { token: string; register: (mcp: McpServer) => void }) {
  // Hex or base64url, at least 128 bits: 32 characters of hex (t8-vf-07: shorter hex would also read
  // as base64url), else 22 of base64url.
  if (!/^[A-Za-z0-9_-]+$/.test(o.token) || o.token.length < (/^[0-9a-f]+$/i.test(o.token) ? 32 : 22))
    throw new Error("WHISPER_MCP_TOKEN is missing, not hex or base64url, or shorter than 128 bits; the core must set it.");
  const want = digest(`Bearer ${o.token}`);
  let port = 0;

  const server = createServer(async (req, res) => {
    // DNS rebinding and browser pages: exact Host only, no Origin at all.
    if (req.headers.host !== `${HOST}:${port}` || req.headers.origin !== undefined) return void res.writeHead(403).end();
    // Equal-length digests, so the compare is constant time.
    if (!timingSafeEqual(digest(req.headers.authorization ?? ""), want)) return void res.writeHead(401).end();
    let parsed: unknown;
    try {
      const raw = await body(req);
      if (raw === undefined) return void res.writeHead(413).end();
      parsed = raw ? JSON.parse(raw) : undefined;
    } catch {
      return void res.writeHead(400).end();
    }
    // t8-vf-08: nothing here may reject unhandled, which would end the sidecar.
    try {
      // Stateless: a fresh server and transport per request.
      const mcp = new McpServer({ name: "whisper", version: "0.1.0" });
      o.register(mcp);
      const transport = new StreamableHTTPServerTransport({ sessionIdGenerator: undefined, enableJsonResponse: true });
      res.on("close", () => {
        transport.close().catch(() => {});
        mcp.close().catch(() => {});
      });
      await mcp.connect(transport);
      await transport.handleRequest(req, res, parsed);
    } catch (e) {
      // The error's name only: its message can quote the request.
      process.stderr.write(`whisper-mcp: a request failed (${e instanceof Error ? e.name : typeof e})\n`);
      if (!res.headersSent) res.writeHead(500);
      res.end();
    }
  });
  await new Promise<void>((r) => server.listen(0, HOST, r));
  port = (server.address() as AddressInfo).port;
  return {
    host: HOST,
    port,
    url: `http://${HOST}:${port}/mcp`,
    close: () =>
      new Promise<void>((r) => {
        server.closeAllConnections();
        server.close(() => r());
      }),
  };
}
