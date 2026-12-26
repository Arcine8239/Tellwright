// A local stand-in for the Anthropic Messages API (streaming included) that plays scripted replies.
// Tests point ANTHROPIC_BASE_URL at it, so no test ever reaches the real API.
import { createServer, type IncomingMessage, type Server } from "node:http";
import type { AddressInfo } from "node:net";

export type Block =
  | { type: "thinking"; thinking: string; signature?: string }
  | { type: "text"; text: string }
  | { type: "tool_use"; id?: string; name: string; input: Record<string, unknown> };

// usage: the tokens the reply reports (vb-hunt-a-M1: a turn that costs more than its run's budget).
export type Reply = { content: Block[]; stop_reason?: "end_turn" | "tool_use"; usage?: { input_tokens?: number; output_tokens?: number }; status?: number };

export type MessagesRequest = {
  model: string;
  stream?: boolean;
  system?: unknown;
  messages: { role: string; content: unknown }[];
  tools?: { name: string }[];
  thinking?: unknown;
};

// A step sees the request (and every tool result so far) and returns the reply.
// A step may wait (async) before it answers: a run still in flight when a test cancels it.
export type Step = Reply | ((req: MessagesRequest) => Reply | Promise<Reply>);

let idCounter = 0;
export const toolUse = (name: string, input: Record<string, unknown> = {}): Reply => ({
  content: [{ type: "tool_use", id: `toolu_${Date.now().toString(36)}_${++idCounter}`, name, input }],
  stop_reason: "tool_use",
});
export const text = (t: string): Reply => ({ content: [{ type: "text", text: t }], stop_reason: "end_turn" });
// t6-31: a reply that starts with Claude's thinking summary (the stub never needs a real key).
export const thinking = (summary: string, reply: Reply): Reply => ({
  ...reply,
  content: [{ type: "thinking", thinking: summary, signature: "stub-signature" }, ...reply.content],
});

export type Stub = {
  url: string;
  // Every request to /v1/messages, in order.
  requests: MessagesRequest[];
  // Only the agent's own turns (requests that carry our tools).
  turns: MessagesRequest[];
  // Every tool_use the stub has played, in order.
  uses: { id: string; name: string }[];
  // Replace the script (a new job, a resumed session).
  play(steps: Step[]): void;
  close(): Promise<void>;
};

const read = (req: IncomingMessage) =>
  new Promise<string>((resolve) => {
    let body = "";
    req.on("data", (c) => (body += c));
    req.on("end", () => resolve(body));
  });

export async function startStub(steps: Step[] = []): Promise<Stub> {
  let script = steps;
  let next = 0;
  const requests: MessagesRequest[] = [];
  const turns: MessagesRequest[] = [];
  const uses: { id: string; name: string }[] = [];

  const server: Server = createServer(async (req, res) => {
    const raw = await read(req);
    const path = (req.url ?? "").split("?")[0];
    if (req.method === "POST" && path.endsWith("/v1/messages/count_tokens")) {
      res.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify({ input_tokens: 10 }));
      return;
    }
    if (req.method !== "POST" || !path.endsWith("/v1/messages")) {
      res.writeHead(404, { "content-type": "application/json" }).end(
        JSON.stringify({ type: "error", error: { type: "not_found_error", message: "stub" } }),
      );
      return;
    }
    const body = JSON.parse(raw) as MessagesRequest;
    requests.push(body);
    const isTurn = (body.tools ?? []).some((t) => t.name?.startsWith("mcp__"));
    let reply: Reply = text("ok");
    if (isTurn) {
      turns.push(body);
      const step = script[next++];
      reply = step === undefined ? text("Done.") : typeof step === "function" ? await step(body) : step;
    }
    uses.push(...send(res, body, reply));
  });
  await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
  const { port } = server.address() as AddressInfo;
  return {
    url: `http://127.0.0.1:${port}`,
    requests,
    turns,
    uses,
    play(s) {
      script = s;
      next = 0;
    },
    close: () =>
      new Promise((r) => {
        server.closeAllConnections();
        server.close(() => r());
      }),
  };
}

function send(res: import("node:http").ServerResponse, req: MessagesRequest, reply: Reply): { id: string; name: string }[] {
  if (reply.status) {
    res.writeHead(reply.status, { "content-type": "application/json" }).end(JSON.stringify({ type: "error", error: { type: "invalid_request_error", message: "stub" } }));
    return [];
  }
  const id = `msg_stub_${++idCounter}`;
  const content = reply.content.map((b) => (b.type === "tool_use" ? { ...b, id: b.id ?? `toolu_stub_${++idCounter}` } : b));
  const stop_reason = reply.stop_reason ?? (content.some((b) => b.type === "tool_use") ? "tool_use" : "end_turn");
  const usage = { input_tokens: 10, output_tokens: 10, cache_creation_input_tokens: 0, cache_read_input_tokens: 0, ...reply.usage };
  const message = { id, type: "message", role: "assistant", model: req.model, content, stop_reason, stop_sequence: null, usage };
  if (!req.stream) {
    res.writeHead(200, { "content-type": "application/json", "request-id": id }).end(JSON.stringify(message));
    return played(content);
  }
  res.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-cache", "request-id": id });
  const ev = (type: string, data: object) => res.write(`event: ${type}\ndata: ${JSON.stringify({ type, ...data })}\n\n`);
  ev("message_start", { message: { ...message, content: [], stop_reason: null, usage: { ...usage, output_tokens: 1 } } });
  content.forEach((b, index) => {
    if (b.type === "thinking") {
      ev("content_block_start", { index, content_block: { type: "thinking", thinking: "", signature: "" } });
      ev("content_block_delta", { index, delta: { type: "thinking_delta", thinking: b.thinking } });
      ev("content_block_delta", { index, delta: { type: "signature_delta", signature: b.signature ?? "stub-signature" } });
    } else if (b.type === "text") {
      ev("content_block_start", { index, content_block: { type: "text", text: "" } });
      ev("content_block_delta", { index, delta: { type: "text_delta", text: b.text } });
    } else {
      ev("content_block_start", { index, content_block: { type: "tool_use", id: b.id, name: b.name, input: {} } });
      ev("content_block_delta", { index, delta: { type: "input_json_delta", partial_json: JSON.stringify(b.input) } });
    }
    ev("content_block_stop", { index });
  });
  ev("message_delta", { delta: { stop_reason, stop_sequence: null }, usage: { output_tokens: usage.output_tokens } });
  ev("message_stop", {});
  res.end();
  return played(content);
}

const played = (content: Block[]) =>
  content.flatMap((b) => (b.type === "tool_use" ? [{ id: b.id as string, name: b.name }] : []));
