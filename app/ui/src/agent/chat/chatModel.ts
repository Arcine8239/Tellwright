import type { RequestRow, SaveInfo, ThreadRow, ThreadView } from "@/bindings";
import { isLive, needsYou, type JobStep } from "../jobModel";
import type { ChatSummary } from "./ChatList";
import type { ChatTurn } from "./ChatThread";

/* Agent AI's chat shapes (chat-0), as the generated bindings carry them. */
export type { ChatSent, SaveInfo, SaveKind, SaveStarted, ThreadMessage, ThreadRow, ThreadView } from "@/bindings";
/** RequestRow.save: what a Save card (tool save_table) is about; no `save` on any other ask. */
export const saveInfoOf = (ask: RequestRow): SaveInfo | null => ask.save ?? null;
/** The Save card's words from the core's `save`: the chat and Jobs draw the same card. */
export const saveCardProps = (info: SaveInfo) => ({
  kind: info.kind,
  path: info.path,
  rows: info.rows,
  columns: info.columns,
  bytes: info.bytes,
  formulaCells: info.guarded_cells,
  replaces: info.replaces,
  synced: info.synced,
});

/** A job's status as the thread shows it. A status it doesn't know is failed, never silently done. */
export function jobState(status: string): ChatTurn["state"] {
  if (needsYou(status)) return "waiting";
  if (isLive(status)) return "working";
  if (status === "done") return "done";
  if (status === "cancelled") return "stopped";
  return "failed";
}

/** One row of the sessions list. `needs`: a card of this chat waits on the user. */
export function summarize(thread: ThreadRow, needs = false): ChatSummary {
  return {
    id: thread.id,
    title: thread.title,
    messages: thread.messages,
    updatedAt: thread.updated_at,
    state: needs || thread.waiting ? "needs" : thread.busy ? "working" : "idle",
  };
}

const answerOf = (steps: readonly JobStep[]): string | undefined => {
  for (let i = steps.length - 1; i >= 0; i--) {
    const s = steps[i];
    if (s.kind === "answer") return s.result_full ?? s.result_summary ?? s.title;
  }
  return undefined;
};

// The core's headline for a text (agent/steps.rs): its first line with words, control characters as
// spaces, cut at 200 characters.
const headlineOf = (text: string) => {
  const first = text.split("\n").map((l) => l.trim()).find(Boolean) ?? "";
  const chars = Array.from(first.replace(/\p{Cc}/gu, " ").trim());
  return chars.length > 200 ? `${chars.slice(0, 199).join("")}\u2026` : chars.join("");
};

/** The thread's turns, oldest first as the core sends them. Steps and asks go to their own job only. */
export function buildTurns(view: ThreadView, stepsByJob: Record<string, JobStep[] | undefined>, asks: readonly RequestRow[]): ChatTurn[] {
  return view.messages.map((m) => {
    const steps = stepsByJob[m.job] ?? [];
    const state = jobState(m.status);
    const answer = answerOf(steps);
    // A stuck job ends with its answer as the reason too: said once, as the answer. Another reason is said.
    const error = state === "failed" && m.headline && !(answer && m.headline === headlineOf(answer)) ? m.headline : undefined;
    return {
      id: m.job,
      user: m.text,
      at: m.created_at,
      state,
      paused: m.status === "ceiling",
      answer,
      steps,
      asks: asks.filter((a) => a.job === m.job),
      error,
    };
  });
}
