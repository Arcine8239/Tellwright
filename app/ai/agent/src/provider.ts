// The agent on an address the user chose ("bring your own AI"). A proxy on loopback stands between the Claude
// Agent SDK and that server: it holds the user's key (the SDK's process gets a per-run token instead), puts in
// the chosen model, translates for OpenAI-compatible servers, refuses redirects, gives every tool call a fresh
// id (a server that repeated one could inherit another call's approval) and counts the tokens, so the spending
// limits hold at the user's price. The gate sees the same calls as ever.
// d237: its port is the one exception to "nothing new listens". One server, 127.0.0.1 only, only while such a
// server is chosen; the core's guard (listener.rs) checks this file for exactly that.
import { randomUUID } from "node:crypto";
import { lookup as dnsLookup } from "node:dns/promises";
import { createServer, request as httpRequest, type IncomingMessage, type ServerResponse } from "node:http";
import { request as httpsRequest } from "node:https";
import { isIP, isIPv4, type AddressInfo } from "node:net";
import { chatStream, fromChat, toChat, type Usage } from "./openai.ts";
import { fromMessages, messagesRequest, messagesStream } from "./messages.ts";

export type Api = "anthropic" | "openai";
// price: US dollars per million tokens (input, output), as the user entered it.
export type ProviderConfig = { api: Api; baseUrl: string; model: string; key: string; price?: [number, number] };
export type Run = { token: string; take(): Usage; over(): boolean; close(): void };
export type Proxy = { url: string; open(budgetUsd?: number): Run; close(): Promise<void> };

// With no price entered, tokens count at Claude Sonnet's, the dearest Whisper knows, so a limit still bites.
export const UNPRICED: [number, number] = [2, 10];
export const SPENT = "Tellwright: this job reached its spending limit.";
const REDIRECTED = "The server answered with a redirect. Tellwright doesn't follow one with your key; set the address it points to.";

export const costOfUsage = (u: Usage, price: [number, number] = UNPRICED) => (u.input * price[0] + u.output * price[1]) / 1_000_000;

// The core's rules (contract K7): this PC is exactly 127.0.0.1, ::1 or localhost; the home network is a private
// address or a name only a home network gives out; everything else is the internet.
type Place = "pc" | "home" | "internet";
function placeOfIp(ip: string): Place {
  if (ip === "127.0.0.1" || ip === "::1") return "pc";
  if (isIPv4(ip)) return /^(10\.|192\.168\.|172\.(1[6-9]|2\d|3[01])\.)/.test(ip) ? "home" : "internet";
  return /^f[cd][0-9a-f]{2}:/i.test(ip) ? "home" : "internet";
}
function placeOf(hostname: string): Place {
  const host = hostname.toLowerCase().replace(/^\[|\]$/g, "");
  if (isIP(host)) return placeOfIp(host);
  if (host === "localhost") return "pc";
  return !host.includes(".") || [".local", ".lan", ".home.arpa"].some((end) => host.endsWith(end)) ? "home" : "internet";
}

// https anywhere; http on this PC, or on the home network once the user said yes. Never the address in an
// error: it may carry a secret.
function checkAddress(raw: string, allowLanHttp: boolean): void {
  let u: URL;
  try {
    u = new URL(raw);
  } catch {
    throw new Error("The agent's server address isn't an address; refusing to start.");
  }
  if (u.username || u.password || u.search || u.hash) throw new Error("The agent's server address must have no name, password, ? or #; refusing to start.");
  if (u.protocol === "https:") return;
  const place = placeOf(u.hostname);
  if (u.protocol === "http:" && (place === "pc" || (allowLanHttp && place === "home"))) return;
  throw new Error("The agent's server address must be https (http only on this PC, or on your home network after you say yes); refusing to start.");
}

type Address = { address: string; family: number };
/** A plain-http name may resolve to this PC or the home network only, or the key would cross the internet bare. */
export function nearbyLookup(resolve: (host: string) => Promise<Address[]> = (h) => dnsLookup(h, { all: true })) {
  return (host: string, opts: { all?: boolean }, done: (err: Error | null, address?: any, family?: number) => void): void => {
    const found = host === "localhost" ? Promise.resolve([{ address: "127.0.0.1", family: 4 }]) : resolve(host);
    found.then((all) => {
      const near = all.filter((a) => placeOfIp(a.address) !== "internet");
      if (!near.length) return done(new Error("not an address on this network"));
      if (opts.all) done(null, near);
      else done(null, near[0].address, near[0].family);
    }, done);
  };
}

// Contract K9: a price counts only if both numbers are finite and above zero; else the limit counts tokens.
export function priceFrom(env: Record<string, string | undefined>): [number, number] | undefined {
  const [i, o] = [env.WHISPER_AGENT_PRICE_IN, env.WHISPER_AGENT_PRICE_OUT].map((r) => Number(r || NaN));
  return Number.isFinite(i) && Number.isFinite(o) && i > 0 && o > 0 ? [i, o] : undefined;
}

/** The provider the core chose for the agent, or undefined: the Anthropic API as before. */
export function providerFromEnv(env: Record<string, string | undefined>): ProviderConfig | undefined {
  const api = env.WHISPER_AGENT_API;
  if (!api) return undefined;
  if (api !== "anthropic" && api !== "openai") throw new Error('WHISPER_AGENT_API must be "anthropic" or "openai"; refusing to start.');
  const baseUrl = env.WHISPER_AGENT_BASE_URL ?? "";
  checkAddress(baseUrl, env.WHISPER_AGENT_ALLOW_LAN_HTTP === "1");
  const model = (env.WHISPER_AGENT_MODEL ?? "").trim();
  if (!model) throw new Error("No model is chosen for the agent; refusing to start.");
  return { api, baseUrl, model, key: env.ANTHROPIC_API_KEY ?? "", price: priceFrom(env) };
}

function endpoint(api: Api, baseUrl: string): string {
  const base = baseUrl.replace(/\/+$/, "");
  if (api === "anthropic") return `${base.replace(/\/v1$/, "")}/v1/messages`;
  return new URL(base).pathname === "/" ? `${base}/v1/chat/completions` : `${base}/chat/completions`;
}

const estimate = (text: string) => Math.ceil(text.length / 4);
const freshId = () => `toolu_w${randomUUID().replaceAll("-", "")}`;

const json = (res: ServerResponse, status: number, body: unknown) => res.writeHead(status, { "content-type": "application/json" }).end(JSON.stringify(body));
const refuse = (res: ServerResponse, status: number, type: string, message: string) => json(res, status, { type: "error", error: { type, message } });
/** Nothing answers at that address: the CLI must not spend minutes asking again. */
const UNREACHABLE = new Set(["ECONNREFUSED", "ENOTFOUND", "EAI_AGAIN", "EHOSTUNREACH", "ENETUNREACH", "EADDRNOTAVAIL"]);
const errorType = (status: number) => (status === 401 || status === 403 ? "authentication_error" : status === 429 ? "rate_limit_error" : status < 500 ? "invalid_request_error" : "api_error");

const read = (req: IncomingMessage) =>
  new Promise<string>((resolve) => {
    const chunks: Buffer[] = [];
    req.on("data", (c) => chunks.push(c));
    req.on("end", () => resolve(Buffer.concat(chunks).toString("utf8")));
  });

type Answered = { status: number; body: IncomingMessage; text(): Promise<string> };
function post(url: string, headers: Record<string, string>, body: string, signal: AbortSignal): Promise<Answered> {
  const u = new URL(url);
  const plain = u.protocol === "http:";
  return new Promise((done, fail) => {
    const r = (plain ? httpRequest : httpsRequest)(u, { method: "POST", headers: { ...headers, "content-length": String(Buffer.byteLength(body)) }, signal, ...(plain ? { lookup: nearbyLookup() as any } : {}) }, (res) =>
      done({ status: res.statusCode ?? 0, body: res, text: () => read(res) }),
    );
    r.on("error", fail);
    r.end(body);
  });
}

async function* sseData(body: AsyncIterable<Uint8Array>): AsyncGenerator<any> {
  const decoder = new TextDecoder();
  let buf = "";
  const parse = (line: string) => {
    if (!line.startsWith("data:")) return undefined;
    const data = line.slice(5).trim();
    if (!data || data === "[DONE]") return undefined;
    try {
      return JSON.parse(data);
    } catch {
      return undefined;
    }
  };
  for await (const chunk of body) {
    buf += decoder.decode(chunk, { stream: true });
    let i: number;
    while ((i = buf.indexOf("\n")) >= 0) {
      const v = parse(buf.slice(0, i).replace(/\r$/, ""));
      buf = buf.slice(i + 1);
      if (v !== undefined) yield v;
    }
  }
  const last = parse((buf + decoder.decode()).replace(/\r$/, ""));
  if (last !== undefined) yield last;
}

type State = { total: Usage; taken: Usage; budget?: number };

// The server's own words are never passed on: they can hold the key or the user's text, and they would
// reach the job's log (contract K4).
function meaning(status: number): string {
  if (status === 401 || status === 403) return "it refused the key";
  if (status === 404) return "it doesn't have this model or this address";
  if (status === 429) return "too many requests, or the account is out of credit";
  if (status >= 500) return "the server failed";
  return "it refused the request (it may be too long, or use something this model can't do)";
}

export async function startProxy(cfg: ProviderConfig): Promise<Proxy> {
  const runs = new Map<string, State>();
  const url = endpoint(cfg.api, cfg.baseUrl);
  const headers: Record<string, string> = { "content-type": "application/json" };
  if (cfg.api === "anthropic") headers["anthropic-version"] = "2023-06-01";
  if (cfg.key) {
    headers.authorization = `Bearer ${cfg.key}`;
    if (cfg.api === "anthropic") headers["x-api-key"] = cfg.key;
  }
  const over = (s: State) => s.budget !== undefined && costOfUsage(s.total, cfg.price) >= s.budget;

  const forward = async (s: State, body: any, res: ServerResponse) => {
    const abort = new AbortController();
    res.on("close", () => abort.abort());
    const out: any = cfg.api === "openai" ? toChat(body, cfg.model) : messagesRequest(body, cfg.model);
    const send = () => post(url, headers, JSON.stringify(out), abort.signal);
    let r = await send();
    let failure: string | undefined;
    if (cfg.api === "openai" && r.status === 400 && out.max_tokens !== undefined) {
      failure = await r.text();
      if (/max(_completion)?_tokens/.test(failure)) {
        delete out.max_tokens;
        failure = undefined;
        r = await send();
      }
    }
    if (r.status >= 300 && r.status < 400) return refuse(res, 502, "api_error", REDIRECTED);
    if (r.status < 200 || r.status >= 300) {
      const status = r.status >= 400 ? r.status : 502;
      r.body.resume();
      return refuse(res, status, errorType(status), `The server said ${r.status}: ${meaning(status)}.`);
    }

    const estimated = estimate(JSON.stringify(out));
    let used: Partial<Usage> = {};
    let chars = 0;
    try {
      if (!body.stream) {
        const answer: any = JSON.parse(await r.text());
        const a = cfg.api === "openai" ? fromChat(answer, cfg.model, freshId) : fromMessages(answer, cfg.model, freshId);
        used = a.usage ?? {};
        chars = a.chars;
        return json(res, 200, a.message);
      }
      res.writeHead(200, { "content-type": "text/event-stream" });
      // Every event's type is one of ours, never the server's string: it goes on a line of its own.
      const emit = (events: any[]) => events.forEach((e) => res.write(`event: ${e.type}\ndata: ${JSON.stringify(e)}\n\n`));
      const chat = cfg.api === "openai" ? chatStream(cfg.model, freshId, estimated) : undefined;
      const messages = chat ? undefined : messagesStream(cfg.model, freshId);
      try {
        for await (const e of sseData(r.body)) emit(chat ? chat.chunk(e) : messages!.event(e));
        if (chat) emit(chat.end());
      } finally {
        used = (chat ?? messages!).usage() ?? {};
        chars = (chat ?? messages!).chars();
      }
      res.end();
    } finally {
      // What the server didn't count is counted from the sizes, so a limit never goes unseen.
      s.total.input += used.input || estimated;
      s.total.output += used.output || Math.ceil(chars / 4);
    }
  };

  const handle = async (req: IncomingMessage, res: ServerResponse) => {
    const token = String(req.headers["x-api-key"] ?? "") || String(req.headers.authorization ?? "").replace(/^Bearer /, "");
    const s = runs.get(token);
    // Contract K6: only our own loopback name, so a web page can't reach it under another one.
    if (req.headers.host !== `127.0.0.1:${(server.address() as AddressInfo).port}`) return refuse(res, 403, "permission_error", "Wrong host.");
    // A browser names a page's Origin here; the SDK sends none.
    if (req.headers.origin !== undefined) return refuse(res, 403, "permission_error", "No web pages.");
    if (!s) return refuse(res, 401, "authentication_error", "Unknown caller.");
    const path = (req.url ?? "").split("?")[0];
    if (req.method === "POST" && path === "/v1/messages/count_tokens") return json(res, 200, { input_tokens: estimate(await read(req)) });
    if (req.method !== "POST" || path !== "/v1/messages") return refuse(res, 404, "not_found_error", "Not found.");
    const raw = await read(req);
    // The run may have closed while the body came in.
    if (runs.get(token) !== s) return refuse(res, 401, "authentication_error", "Unknown caller.");
    if (over(s)) return refuse(res, 400, "invalid_request_error", SPENT);
    await forward(s, JSON.parse(raw), res);
  };

  const server = createServer((req, res) => {
    handle(req, res).catch((e) => {
      // Only an error code such as ECONNREFUSED: a parse error's text quotes the reply.
      const code = String(e?.code ?? "");
      const message = `Couldn't get an answer from the server${/^[A-Z][A-Z_0-9]+$/.test(code) ? ` (${code})` : ""}.`;
      // The CLI retries a 502 about ten times over some minutes unless this header says not to.
      if (!res.headersSent && UNREACHABLE.has(code)) res.setHeader("x-should-retry", "false");
      if (!res.headersSent) refuse(res, 502, "api_error", message);
      else if (!res.writableEnded) res.end(`event: error\ndata: ${JSON.stringify({ type: "error", error: { type: "api_error", message } })}\n\n`);
    });
  });
  await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));

  return {
    url: `http://127.0.0.1:${(server.address() as AddressInfo).port}`,
    open(budgetUsd) {
      const token = `run-${randomUUID()}`;
      const s: State = { total: { input: 0, output: 0 }, taken: { input: 0, output: 0 }, budget: budgetUsd };
      runs.set(token, s);
      return {
        token,
        take() {
          const u = { input: s.total.input - s.taken.input, output: s.total.output - s.taken.output };
          s.taken = { ...s.total };
          return u;
        },
        over: () => over(s),
        close: () => void runs.delete(token),
      };
    },
    close: () => new Promise<void>((r) => (server.closeAllConnections(), server.close(() => r()))),
  };
}
