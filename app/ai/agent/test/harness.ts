// Drives one in-process sidecar over in-memory stdio, against the stub Anthropic API and the fake BrowserOS.
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { randomBytes } from "node:crypto";
import { PassThrough } from "node:stream";
import { runSidecar } from "../src/main.ts";
import { startStub, type Step, type Stub } from "./stub-anthropic.ts";
import { startFakeBrowserOS, type FakeBrowserOS } from "./fake-browseros.ts";

export const KEY = "sk-test-123";
export type Msg = Record<string, any>;

export type Sidecar = {
  lines: Msg[];
  raw: string[];
  send(msg: Msg): void;
  waitFor(pred: (m: Msg) => boolean, ms?: number): Promise<Msg>;
  end(): void;
  done: Promise<void>;
};

// version: the core's block version (get_tab and get_block give it; vb-hunt-a-M9). Left out, none is given.
export type CoreBlock = { id: number; tab: number; block_type: string; origin: "agent" | "user"; user_edited: boolean; pinned?: boolean; fields?: Record<string, unknown>; version?: number };

export type CoreReplies = {
  // The dashboard's tabs to start with (default none).
  tabs?: { id: number; name: string }[];
  // The dashboard's blocks to start with, with their provenance (default none). add_block adds agent blocks.
  blocks?: CoreBlock[];
  // Answer to a dashboard op (default: like the core, new ids for create_tab and add_block).
  op?: (m: Msg) => { ok: boolean; error?: string; block_id?: number; tab_id?: number };
  // Answer to a local tool call (default ok, no data). Undefined: no answer at all (t8-vf-04).
  tool?: (m: Msg) => { ok: boolean; data?: unknown; error?: string } | undefined;
  // The user's answer to each approval_request (undefined: leave it pending).
  approve?: (m: Msg) => boolean | undefined;
};

export function start(opts: { env: Record<string, string>; dataDir: string; now?: () => number; core?: CoreReplies; noHook?: boolean; browserosCandidates?: string[]; timeZone?: string; lookupTimeoutMs?: number; net?: Parameters<typeof runSidecar>[0]["net"]; openWaitMs?: number; startSonnet?: boolean }): Sidecar {
  // The core's side, as t12's agent_dashboard_apply: ids are integers, list_tabs gives {id, name}.
  const tabs = [...(opts.core?.tabs ?? [])];
  const blocks = [...(opts.core?.blocks ?? [])];
  let nextId = 100;
  const op = (m: Msg) => {
    if (m.op.op === "create_tab") {
      tabs.push({ id: nextId, name: m.op.name });
      return { ok: true, tab_id: nextId++ };
    }
    if (m.op.op === "add_block") {
      blocks.push({ id: nextId, tab: m.op.tab, block_type: m.op.block_type, origin: "agent", user_edited: false, fields: m.op.fields });
      return { ok: true, block_id: nextId++ };
    }
    return { ok: true };
  };
  const tool = (m: Msg) => {
    if (m.tool === "list_tabs") return { ok: true, data: tabs };
    // t12's get_tab: one tab's blocks, with provenance and content.
    // The core's get_tab: the tab's newest blocks that fit its cap, and how many it left out.
    if (m.tool === "get_tab") return { ok: true, data: { blocks: blocks.filter((b) => b.tab === m.input.tab).map((b) => ({ pinned: false, fields: {}, ...b })), truncated: 0 } };
    if (m.tool === "get_block") {
      const b = blocks.find((x) => x.id === m.input.block_id);
      return b ? { ok: true, data: { pinned: false, fields: {}, ...b } } : { ok: false, error: "not_found" };
    }
    return { ok: true };
  };
  const input = new PassThrough();
  const output = new PassThrough();
  const lines: Msg[] = [];
  const raw: string[] = [];
  const waiters: (() => void)[] = [];
  const send = (msg: Msg) => input.write(JSON.stringify(msg) + "\n");
  let buf = "";
  output.on("data", (chunk) => {
    buf += chunk;
    let i: number;
    while ((i = buf.indexOf("\n")) >= 0) {
      const line = buf.slice(0, i);
      buf = buf.slice(i + 1);
      raw.push(line);
      const m = JSON.parse(line) as Msg;
      lines.push(m);
      // Play the core's part for ops and local tool calls.
      if (m.type === "op") send({ type: "op_result", op_id: m.op_id, ...(opts.core?.op ?? op)(m) });
      const answer = m.type === "tool_call" ? (opts.core?.tool ?? tool)(m) : undefined;
      if (answer) send({ type: "tool_result", call_id: m.call_id, ...answer });
      const allow = m.type === "approval_request" ? opts.core?.approve?.(m) : undefined;
      if (allow !== undefined) send({ type: "approval", request_id: m.request_id, allow });
      waiters.splice(0).forEach((w) => w());
    }
  });
  // testStub: the only way to point the sidecar at the loopback stub API.
  // No candidates unless a test gives them: a test never reaches the user's real BrowserOS ports.
  const done = runSidecar({ input, output, env: opts.env, dataDir: opts.dataDir, now: opts.now, testStub: true, testNoHook: opts.noHook, browserosCandidates: opts.browserosCandidates ?? [], timeZone: opts.timeZone, lookupTimeoutMs: opts.lookupTimeoutMs, net: opts.net ?? { resolve: async () => ["93.184.215.14"], head: async () => 200 }, openWaitMs: opts.openWaitMs, startSonnet: opts.startSonnet });
  const waitFor = (pred: (m: Msg) => boolean, ms = 60_000) =>
    new Promise<Msg>((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error(`timed out; lines: ${JSON.stringify(lines).slice(0, 3000)}`)), ms);
      const check = () => {
        const hit = lines.find(pred);
        if (hit) {
          clearTimeout(timer);
          resolve(hit);
        } else waiters.push(check);
      };
      check();
    });
  return { lines, raw, send, waitFor, end: () => input.end(), done };
}

export type World = { stub: Stub; fb: FakeBrowserOS; dataDir: string; env: Record<string, string>; token: string; close(): Promise<void> };

export async function world(steps: Step[] = [], extraEnv: Record<string, string> = {}): Promise<World> {
  const stub = await startStub(steps);
  const fb = await startFakeBrowserOS();
  const dataDir = mkdtempSync(join(tmpdir(), "whisper-agent-"));
  const token = randomBytes(32).toString("hex");
  const env: Record<string, string> = {
    PATH: process.env.PATH ?? "",
    SYSTEMROOT: process.env.SYSTEMROOT ?? process.env.SystemRoot ?? "",
    ANTHROPIC_API_KEY: KEY,
    ANTHROPIC_BASE_URL: stub.url,
    BROWSEROS_MCP_URL: fb.url,
    WHISPER_MCP_TOKEN: token,
    ...extraEnv,
  };
  return { stub, fb, dataDir, env, token, close: async () => (await stub.close(), await fb.close()) };
}

export const isType = (type: string, job = "j1") => (m: Msg) => m.type === type && (m.job === undefined || m.job === job);
export const tools = (fb: FakeBrowserOS) => fb.calls.map((c) => c.tool);
