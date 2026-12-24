import { invoke } from "@tauri-apps/api/core";
import { commands } from "@/bindings";
import type { JobStep } from "./jobModel";

/**
 * t6-31 (decision 70): Agent AI's job timeline commands. Through the generated bindings once they
 * exist, else the same command by name (their bindings follow their cargo slot).
 */
type Result<T> = { status: "ok"; data: T } | { status: "error"; error: string };

async function call<T>(binding: string, command: string, args: Record<string, unknown>): Promise<Result<T>> {
  const fn = (commands as unknown as Record<string, unknown>)[binding];
  try {
    if (typeof fn === "function") return await (fn as (...a: unknown[]) => Promise<Result<T>>)(...Object.values(args));
    return { status: "ok", data: await invoke<T>(command, args) };
  } catch (e) {
    return { status: "error", error: String(e) };
  }
}

/** A job's whole timeline, in order, nothing filtered. */
export const jobSteps = (job: string) => call<JobStep[]>("agentJobSteps", "agent_job_steps", { job });
/** A finished job has been opened: it leaves the badge. */
export const jobSeen = (job: string) => call<null>("agentJobSeen", "agent_job_seen", { job });
/** d195: Stop for one job; the core ends it whether or not the sidecar answers. */
export const jobStop = (job: string) => call<null>("agentJobStop", "agent_job_stop", { job });
/** The $2 "Continue?" answer: true allows another $2, false stops the job. */
export const jobContinue = (job: string, go: boolean) => call<null>("agentJobContinue", "agent_job_continue", { job, go });
