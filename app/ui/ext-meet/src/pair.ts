import type { Pairing, ReaderEvent } from "./events";
import { pairingFrom, type SendResult } from "./post";

export interface PairResult {
  tone: "ok" | "warn" | "error";
  text: string;
  /** What the test send returned; absent when the input was invalid and nothing was sent. */
  result?: SendResult;
}

interface PairDeps {
  save(p: Pairing): Promise<void>;
  send(e: ReaderEvent, p: Pairing): Promise<SendResult>;
}

/** Saves the port and pairing code from the options page, then checks Tellwright answers. */
export async function pair(raw: { port: string; token: string }, deps: PairDeps, now = Date.now()): Promise<PairResult> {
  const p = pairingFrom(raw);
  if (!p) return { tone: "error", text: "Enter the port (1 to 65535) and the pairing code shown in Tellwright." };
  await deps.save(p);
  const test: ReaderEvent = { t_ms: now, platform: "meet", kind: { type: "Status", readers: "ok", reason: "pairing-test" } };
  const result = await deps.send(test, p);
  if (result === "ok") return { tone: "ok", result, text: "Paired. Tellwright will name everyone in your next call." };
  if (result === "refused")
    return { tone: "error", result, text: "Tellwright didn't accept that code. Copy it again from Tellwright's Meetings settings." };
  return { tone: "warn", result, text: `Saved. Tellwright didn't answer on port ${p.port}. Open Tellwright, then test again.` };
}
