// t6-31 (decision 70): the Jobs list and the job timeline's data, how jobs order, how the run line reads.
import type { JobRow, RequestRow } from "@/bindings";
import { cleanSummary, shown } from "./text";

/**
 * The fields only a job's own row carries (t6-31-be b2f64303 made them required in JobRow). An ask
 * whose job isn't listed has no row, so its job has none of these: nothing is made up for it, and
 * the UI already leaves out what isn't there (no source tag, no run line, no tokens).
 */
type RowOnly = "headline" | "source" | "models" | "started_at" | "ended_at" | "input_tokens" | "output_tokens" | "seen" | "seen_at";

/** One step of a job's timeline (agent_job_steps). */
export type JobStep = {
  seq: number;
  at: string;
  kind: "reasoning" | "text" | "tool" | "approval" | "error" | "route" | "answer" | "screenshot" | string;
  model: string | null;
  title: string;
  input: string | null;
  result_summary: string | null;
  result_full: string | null;
  thinking: string | null;
  status: "ok" | "error" | "waiting" | "approved" | "denied" | "info" | string;
  /** The tool's own run time; since F5 (Agent AI), from the user's yes to the result. */
  duration_ms: number | null;
  /** F5: how long the call waited for the user's yes; absent or null when it didn't wait. */
  wait_ms?: number | null;
  input_tokens: number;
  output_tokens: number;
  cost_usd: number;
  decided: { auto: boolean; rule: string } | null;
  /** Who ended an approval step: the user, Stop all, or the cancel of its repeating job (d186). */
  answered_by: "user" | "stop_all" | "schedule" | "stop" | null;
  answered_at: string | null;
  request_id?: string | null;
};

/** A job as the Jobs tab shows it: its row (whole when listed) and the asks waiting on it. */
export type JobItem = Omit<JobRow, RowOnly | "can_reply"> & Partial<Pick<JobRow, RowOnly>> & { asks: RequestRow[]; can_reply?: boolean };

/** Jobs that need the user: an approval waiting, or paused at the $2 ceiling ("ceiling"). */
const NEEDS_YOU = new Set(["waiting", "ceiling"]);
/** A job waiting on an ask or paused at $2: the list's top group, and the Jobs tab's count (design pass 7). */
export const needsYou = (status: string) => NEEDS_YOU.has(status);
/** Jobs still going ("paused" too: Stop all can still end it). */
// d195: "not_responding" is a running job the sidecar has said nothing about for 3 minutes.
const GOING = new Set(["queued", "running", "not_responding", "paused"]);

/** A job Stop all can still stop: it is going or waiting on the user. */
export const isLive = (status: string) => NEEDS_YOU.has(status) || GOING.has(status);

const rank = (status: string) => (NEEDS_YOU.has(status) ? 0 : GOING.has(status) ? 1 : 2);

/** Needs-you first, then going, then finished; newest first within each group. */
export function orderJobs<T extends { status: string; created_at: string }>(jobs: readonly T[]): T[] {
  return [...jobs].sort((a, b) => rank(a.status) - rank(b.status) || Date.parse(b.created_at) - Date.parse(a.created_at));
}

/**
 * A step that asked the user, waited for them, was refused or failed. It is never folded away; only
 * quiet steps fold.
 */
export const isQuietStep = (s: JobStep) =>
  s.kind !== "approval" &&
  s.kind !== "error" &&
  !["error", "waiting", "approved", "denied"].includes(s.status) &&
  !s.wait_ms &&
  !s.answered_by &&
  s.decided?.auto !== false;

/**
 * A running job, seen live. `words`: the agent's latest line, or a later notice from the app (a browser
 * being opened, an ending not accepted). `failed`: the last thing it did didn't work; `after`: and that
 * came after the words. A thought and a change of model are neither.
 */
export function liveStep(steps: readonly JobStep[]): { words: string; failed: boolean; after: boolean } {
  let words = "";
  let failed: boolean | undefined;
  let after = false;
  for (let i = steps.length - 1; i >= 0 && !(words && failed !== undefined); i--) {
    const s = steps[i];
    if (s.kind === "reasoning" || s.kind === "route") continue;
    if (s.kind === "text") {
      words ||= shown(s.result_full ?? s.result_summary ?? s.title ?? "").trim();
      continue;
    }
    if (failed !== undefined) continue;
    // The user's no is theirs, not a step that didn't work (the sidecar's own words for it).
    failed = s.status === "error" && !s.result_summary?.startsWith("The user said no");
    after = !words;
    if (!words && s.status === "info") words = shown(s.title).trim();
  }
  return { words, failed: failed ?? false, after };
}

/** "0.4 s", "38 s", "1 m 31 s", "6 m 02 s"; empty when unknown. */
export function formatDuration(ms: number | null | undefined): string {
  if (ms === null || ms === undefined || Number.isNaN(ms)) return "";
  if (ms < 1000) return `${(ms / 1000).toFixed(1)} s`;
  const s = Math.round(ms / 1000);
  if (s < 60) return `${s} s`;
  return `${Math.floor(s / 60)} m ${String(s % 60).padStart(2, "0")} s`;
}

/** Token counts in thousands: "0.4k", "9.8k", "36k", "690k". */
export function formatTokens(n: number): string {
  if (!n) return "0";
  const k = n / 1000;
  return k >= 10 ? `${Math.round(k)}k` : `${k.toFixed(1)}k`;
}

const MODEL = /^claude-(haiku|sonnet|opus|fable)-(\d+)-(\d+)$/;

/** "claude-haiku-5-5" reads "Haiku 5.5"; an id it doesn't know stays as it is. */
export function modelName(id: string): string {
  const m = MODEL.exec(id);
  return m ? `${m[1][0].toUpperCase()}${m[1].slice(1)} ${m[2]}.${m[3]}` : id;
}

// A job known only by its ask is titled by the ask's first line, kept short: the ask shows in full below.
const TITLE_MAX = 120;
const shortTitle = (text: string) => {
  const line = text.split("\n", 1)[0].trim();
  return line.length > TITLE_MAX ? `${line.slice(0, TITLE_MAX).trimEnd()}…` : line;
};

/**
 * Jobs with the asks waiting on them. A job with an ask reads "waiting" (a ceiling pause stays
 * "ceiling"); an ask whose job isn't listed shows as a waiting job of its own, so no ask is ever hidden.
 */
export function jobsWithAsks(jobs: readonly JobRow[], asks: readonly RequestRow[]): JobItem[] {
  const byJob = new Map<string, RequestRow[]>();
  for (const a of asks) byJob.set(a.job, [...(byJob.get(a.job) ?? []), a]);
  const out: JobItem[] = jobs.map((j) => {
    const mine = byJob.get(j.id) ?? [];
    byJob.delete(j.id);
    const status = mine.length > 0 && j.status !== "ceiling" ? "waiting" : j.status;
    // vc-dfp-L3: the job's own words show no hidden or direction controls.
    // Rows from an older core may lack a field: only strings are cleaned, anything else passes as it was.
    return { ...j, text: typeof j.text === "string" ? shown(j.text) : j.text, headline: typeof j.headline === "string" ? shown(j.headline) : j.headline, status, asks: mine };
  });
  for (const [id, mine] of byJob)
    out.push({
      id,
      text: shortTitle(cleanSummary(mine[0].summary).text),
      status: "waiting",
      created_at: mine[0].created_at,
      due_at: null,
      late: false,
      cost_usd: 0,
      asks: mine,
    });
  return out;
}

/**
 * Where each waiting ask's card goes in a job's timeline: the approval step that carries its id
 * (JobStep.request_id, Agent AI 4943832), else the last waiting approval step; an ask with no step
 * to sit at goes at the end (`rest`), so none is ever hidden.
 */
export function placeAsks(
  steps: readonly { kind: string; status: string; request_id?: string | null }[],
  asks: readonly RequestRow[],
): { at: Map<number, RequestRow[]>; rest: RequestRow[] } {
  const at = new Map<number, RequestRow[]>();
  const rest: RequestRow[] = [];
  const lastWaiting = steps.map((st) => st.kind === "approval" && st.status === "waiting" && !st.request_id).lastIndexOf(true);
  for (const a of asks) {
    const own = steps.findIndex((st) => st.kind === "approval" && st.request_id === a.id);
    const i = own >= 0 ? own : lastWaiting;
    if (i < 0) rest.push(a);
    else at.set(i, [...(at.get(i) ?? []), a]);
  }
  return { at, rest };
}
