import { commands } from "@/bindings";

/** t6-32 (decision 71): Agent AI's Stop all and daily cap commands, through the generated bindings. */

// A command that throws (rather than answering an error) still reads as an error.
const caught = (e: unknown) => ({ status: "error" as const, error: String(e) });

/** Cancels every running and queued job and denies every pending ask; how many it stopped. */
export const stopAll = () => commands.agentStopAll().catch(caught);
/** Sets today's spending cap in US dollars ($0.50 to $50); the core says why when it refuses. */
export const spendCapSet = (usd: number) => commands.agentSpendCapSet(usd).catch(caught);
