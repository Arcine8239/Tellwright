import { invoke } from "@tauri-apps/api/core";
import { commands } from "@/bindings";
import { cleanSummary } from "./text";

/**
 * t6-30 (decision 66, G16): scheduled jobs run with work mode off (agent only), behind a setting that
 * is on by default; a run missed while Whisper was closed or the PC asleep gets a Run now / Skip notice.
 * Agent AI's core commands, through the generated bindings.
 */

/** Why a run was missed, when the core says (Agent AI's MissedRow.reason); absent when it doesn't. */
export type MissedReason = "whisper_closed" | "work_mode_off";
export type Missed = { id: number; text: string; dueAt: string; reason?: MissedReason };
const REASONS = new Set<string>(["whisper_closed", "work_mode_off"]);

/** AgentJobs.missed as notices: one per job (the newest miss), oldest job first; unreadable rows dropped. */
export function readMissed(jobs: unknown): Missed[] {
  const list = (jobs as { missed?: unknown } | null)?.missed;
  if (!Array.isArray(list)) return [];
  const byJob = new Map<number, Missed>();
  for (const m of list as Record<string, unknown>[]) {
    const id = m?.schedule_id;
    const dueAt = typeof m?.due_at === "string" ? m.due_at : "";
    if (typeof id !== "number" || Number.isNaN(Date.parse(dueAt))) continue;
    const text = cleanSummary(typeof m.text === "string" ? m.text : "").text.trim();
    const reason = typeof m.reason === "string" && REASONS.has(m.reason) ? (m.reason as MissedReason) : null;
    const seen = byJob.get(id);
    if (!seen || Date.parse(dueAt) > Date.parse(seen.dueAt)) byJob.set(id, { id, text, dueAt, ...(reason ? { reason } : {}) });
  }
  return [...byJob.values()].sort((a, b) => Date.parse(a.dueAt) - Date.parse(b.dueAt));
}

/**
 * The line that says when a repeating job runs. Only a setting known to be on promises runs with work
 * mode off; off or unknown (no core answer) gets the conservative line (vc-t6-30fe-L1).
 */
export function runsLineKey(wake: boolean | null): string {
  return wake === true ? "agent.wake.runsWhileOpen" : "agent.wake.runsOnlyInWorkMode";
}

/** When a run was missed: its time if it was today, else its day and time too (vc-t6-30fe-L2). */
export function missedWhen(dueAt: string, now: Date, lang: string): string {
  const d = new Date(dueAt);
  const today = d.getFullYear() === now.getFullYear() && d.getMonth() === now.getMonth() && d.getDate() === now.getDate();
  return new Intl.DateTimeFormat(
    lang,
    today ? { hour: "numeric", minute: "2-digit" } : { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" },
  ).format(d);
}

// A command that throws (rather than answering an error) still reads as an error.
const caught = (e: unknown) => ({ status: "error" as const, error: String(e) });

export const wakeGet = () => commands.agentWakeGet().catch(caught);
export const wakeSet = (on: boolean) => commands.agentWakeSet(on).catch(caught);
export const missedRun = (scheduleId: number) => commands.agentMissedRun(scheduleId).catch(caught);
export const missedSkip = (scheduleId: number) => commands.agentMissedSkip(scheduleId).catch(caught);

// "Open BrowserOS with work mode". Called by name until the generated bindings carry these, as
// quickData does.

/** Whether the switch is on; null when BrowserOS isn't installed or the core can't say. */
export async function openBrowserGet(): Promise<boolean | null> {
  try {
    if ((await invoke<boolean>("agent_browser_installed")) !== true) return null;
    const on = await invoke<boolean>("agent_browser_with_work_mode_get");
    return typeof on === "boolean" ? on : null;
  } catch {
    return null;
  }
}

export const openBrowserSet = (on: boolean) =>
  invoke("agent_browser_with_work_mode_set", { on }).then(() => ({ status: "ok" as const }), caught);
