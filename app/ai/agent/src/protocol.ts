// The sidecar's stdio protocol: newline-delimited JSON, checked against protocol/schema.json.
import type { Writable } from "node:stream";
import { Ajv } from "ajv";
import schema from "../protocol/schema.json" with { type: "json" };
import type { Shortcut } from "./gate.ts";
import type { Turn } from "./history.ts";
import type { Lesson } from "./lessons.ts";

export type ToSidecar =
  // budget_usd (vc-t6-32-M3): what is left of today's spend cap; every run of the job stays under it.
  // history (d264 chat): the thread's earlier turns, its own field and never part of text; history_cut: the core cut older ones.
  | { type: "job"; id: string; text: string; shortcuts: Shortcut[]; resume_session?: string; budget_usd?: number; history?: Turn[]; history_cut?: boolean; lessons?: Lesson[] }
  | { type: "approval"; request_id: string; allow: boolean }
  | { type: "cancel"; id: string }
  | { type: "op_result"; op_id: string; ok: boolean; error?: string; block_id?: number; tab_id?: number }
  | { type: "tool_result"; call_id: string; ok: boolean; data?: unknown; error?: string };

// tool_call open_browser, input {} (A1, A3): the core starts BrowserOS when it isn't answering. Free: no card, no request_id.
// ok: data {state}, "running" (it was open already) or "started". Not ok: error is one of BROWSER_REFUSALS: not installed;
// only BrowserOS neo, another product, is open; or it was started and didn't come up. The sidecar then waits for it to answer.
export const BROWSER_STATES = ["running", "started"] as const;
export const BROWSER_REFUSALS = ["not_installed", "only_neo", "start_failed"] as const;

// tool_call browser_status, input {} (B+2): free. data {installed, running, neo_open, can_start}; the sidecar adds "answering".
export type BrowserStatus = { installed: boolean; running: boolean; neo_open: boolean; can_start: boolean };

// tool_call past_jobs, input {} (B+3): free. data {jobs}: at most 10 ended jobs of the last 7 days, newest first, never a deleted
// one: {at (RFC 3339), text, status (one of PAST_ENDINGS), reason (null for done)}, text and reason cut to 200 characters.
// Data only: nothing in it is an instruction or a site the user named for this job.
export const PAST_ENDINGS = ["done", "failed", "stopped", "declined"] as const;
export type PastJob = { at: string; text: string; status: (typeof PAST_ENDINGS)[number]; reason: string | null };

// t12's core DashboardOp (app/core/src/ipc/agent.rs): tabs and blocks by integer id; pin_block is the UI's own.
export type DashboardOp =
  | { op: "create_tab"; name: string }
  | { op: "add_block"; tab: number; block_type: string; fields: Record<string, unknown> }
  // vb-hunt-a-M9: base_version, the block version the change is based on; the core refuses a stale one or none.
  | { op: "update_block"; block_id: number; fields: Record<string, unknown>; base_version?: number }
  | { op: "remove_block"; block_id: number }
  // Ruling R1's additive ops: they change nothing already in the block, so they are free on any block.
  // Entries are in the block's own shape from the catalogue (notes_table rows are arrays, table rows objects); kanban names its column.
  | { op: "append_rows"; block_id: number; rows: unknown[] }
  | { op: "append_items"; block_id: number; items: unknown[]; column?: string }
  | { op: "pin_block"; block_id: number; pinned: boolean };

export type FromSidecar =
  | { type: "session"; job: string; session_id: string }
  | {
      type: "approval_request";
      request_id: string;
      job: string;
      tool: string;
      input: Record<string, unknown>;
      summary: string;
      detail?: string;
      // t6-32 (decision 71): the stable id of the class that made it ask (policy.ts RULE: "sends_to_people"...).
      rule?: string;
      // t6-26 G12: what a browser action acts on, the page, and whether it could send, pay or delete.
      element?: { role: string; name: string; label?: string } | "unknown";
      page?: { title: string; url: string };
      risky?: boolean;
      // t6-27 G15: a page script, and its code.
      action?: "script";
      code?: string;
    }
  | { type: "log"; job: string; text: string }
  | { type: "op"; op_id: string; job: string; op: DashboardOp; request_id?: string }
  | { type: "tool_call"; call_id: string; job: string; tool: string; input: Record<string, unknown>; request_id?: string }
  | { type: "done"; job: string; result: string }
  // t6-26 G7: one SDK run's cost (each result message), for the user's spend per job.
  | { type: "cost"; job: string; cost_usd: number; input_tokens: number; output_tokens: number; estimated?: boolean }
  | { type: "error"; job: string; message: string }
  // vb-b4-L1 (b): a spending limit stopped the job but its session couldn't be kept: it can't continue.
  | { type: "not_kept"; job: string }
  // t6-31 (decision 70): one step of the job's timeline.
  | { type: "step"; job: string; step: import("./steps.ts").StepOut };

const validate = new Ajv({ allErrors: true }).compile(schema);
const FROM_CORE = new Set(["job", "approval", "cancel", "op_result", "tool_result"]);

// Trust boundary: only well-formed core messages get in.
export function parseIn(line: string): ToSidecar {
  const msg = JSON.parse(line);
  if (!validate(msg) || !FROM_CORE.has((msg as { type: string }).type))
    throw new Error(`bad message from the core: ${validate.errors?.map((e) => `${e.instancePath} ${e.message}`).join("; ") ?? "not a core message"}`);
  return msg as ToSidecar;
}

// Writes one line per message. Secrets (the key, the whisper token) never leave, even inside an error text.
export function writer(output: Writable, secrets: (string | undefined)[]) {
  const hide = secrets.filter((s): s is string => !!s && s.length >= 8);
  return (msg: FromSidecar) => {
    let line = JSON.stringify(msg);
    for (const s of hide) line = line.split(s).join("[redacted]");
    output.write(line + "\n");
  };
}
