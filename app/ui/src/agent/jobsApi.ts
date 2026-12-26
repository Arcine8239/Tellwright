import { call } from "./coreCall";
import type { JobStep } from "./jobModel";

// t6-31 (decision 70): Agent AI's job timeline commands.

/** A job's whole timeline, in order, nothing filtered. */
export const jobSteps = (job: string) => call<JobStep[]>("agentJobSteps", "agent_job_steps", { job });
/** A finished job has been opened: it leaves the badge. */
export const jobSeen = (job: string) => call<null>("agentJobSeen", "agent_job_seen", { job });
/** d195: Stop for one job; the core ends it whether or not the sidecar answers. */
export const jobStop = (job: string) => call<null>("agentJobStop", "agent_job_stop", { job });
/** The $2 "Continue?" answer: true allows another $2, false stops the job. */
export const jobContinue = (job: string, go: boolean) => call<null>("agentJobContinue", "agent_job_continue", { job, go });
/** A reply to an ended job: the next job of its chat (a chat is made for a job that had none). */
export const jobReply = (job: string, text: string) => call<{ thread: string; job: string }>("agentJobReply", "agent_job_reply", { job, text });
