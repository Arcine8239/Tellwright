import type { Pairing, ReaderEvent } from "./events";

export type FetchFn = (url: string, init: RequestInit) => Promise<Response>;

/** The stored pairing, if it is complete and valid; otherwise null (and nothing is ever posted). */
export function pairingFrom(raw: unknown): Pairing | null {
  if (!raw || typeof raw !== "object") return null;
  const { port, token } = raw as { port?: unknown; token?: unknown };
  const p = typeof port === "string" && port.trim() !== "" ? Number(port) : port;
  if (typeof p !== "number" || !Number.isInteger(p) || p < 1 || p > 65535) return null;
  if (typeof token !== "string" || token.trim() === "") return null;
  return { port: p, token: token.trim() };
}

export type SendResult = "ok" | "refused" | "unreachable" | "unpaired";

/** How long a post may take. Posts go one at a time, so a listener that hangs would hold up every
 * later event; past this the event is dropped as unreachable (vb-n2). */
export const POST_TIMEOUT_MS = 2000;

/** Posts one event to Whisper's listener on this PC and says how it went. */
export async function send(
  event: ReaderEvent,
  pairing: Pairing | null,
  fetchFn: FetchFn = fetch,
  timeoutMs = POST_TIMEOUT_MS,
): Promise<SendResult> {
  if (!pairing) return "unpaired";
  try {
    const res = await fetchFn(`http://127.0.0.1:${pairing.port}/events`, {
      method: "POST",
      headers: { "Content-Type": "application/json", "X-Whisper-Token": pairing.token },
      body: JSON.stringify(event),
      signal: AbortSignal.timeout(timeoutMs),
    });
    if (res.ok) return "ok";
    return res.status === 401 || res.status === 403 ? "refused" : "unreachable";
  } catch {
    // Whisper isn't running, or didn't answer in time: the event is simply dropped.
    return "unreachable";
  }
}

/** Posts one event; true when the listener accepted it. */
export async function post(event: ReaderEvent, pairing: Pairing | null, fetchFn: FetchFn = fetch): Promise<boolean> {
  return (await send(event, pairing, fetchFn)) === "ok";
}
