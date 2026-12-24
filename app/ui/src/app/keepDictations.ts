import { useCallback, useEffect, useState, useSyncExternalStore } from "react";
import { listen } from "@tauri-apps/api/event";
import { commands } from "@/bindings";

/**
 * The user's own switch for decision 67's capture (CoS ruling on VB LM-M2; Dict Backend):
 * "Keep my last dictations for 7 days to help fix mistakes". Off by
 * default; only the user's click turns it on, and turning it off deletes every kept dictation.
 * Settings' switch, the footer's indicator (and the tray's line, KD-L1) share one value: what the
 * core said last (its reply to a change, or its "keep-dictations" event).
 */
export const KEEP_DICTATIONS_EVENT = "keep-dictations";
const ok = async (r: Promise<{ status: "ok"; data: boolean } | { status: "error"; error: string }>) => {
  const v = await r;
  if (v.status === "error") throw new Error(v.error);
  return v.data;
};
export const keepDictationsGet = () => ok(commands.keepDictationsGet());
export const keepDictationsSet = (on: boolean) => ok(commands.keepDictationsSet(on));

/**
 * What the core said last. Unknown until it answers: never shown as off (vc-kd-L1). A read that fails
 * is tried once more by itself; if that fails too the setting is "unreadable" (shown as such, with
 * Retry) until a read or the core's event says.
 */
type KeepState = { on: boolean | null; unreadable: boolean };
let state: KeepState = { on: null, unreadable: false };
let started = false;
const subscribers = new Set<() => void>();
const setState = (next: KeepState) => {
  state = next;
  subscribers.forEach((f) => f());
};
const put = (on: boolean) => setState({ on, unreadable: false });
const subscribe = (f: () => void) => {
  subscribers.add(f);
  return () => subscribers.delete(f);
};
const AUTO_RETRY_MS = 800;
function read(retriesLeft: number) {
  keepDictationsGet().then(put, () => {
    if (retriesLeft > 0) setTimeout(() => read(retriesLeft - 1), AUTO_RETRY_MS);
    else if (state.on === null) setState({ on: null, unreadable: true });
  });
}
function start() {
  if (started) return;
  started = true;
  read(1);
  void listen<boolean>(KEEP_DICTATIONS_EVENT, (e) => put(e.payload === true)).catch(() => {});
}
/** Try reading again after "couldn't check" (the user's Retry). */
export function retryKeepDictations() {
  setState({ on: state.on, unreadable: false });
  read(0);
}

export function useKeepDictations() {
  const { on, unreadable } = useSyncExternalStore(subscribe, () => state);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(start, []);
  const set = useCallback(async (next: boolean) => {
    setBusy(true);
    setError(null);
    try {
      put(await keepDictationsSet(next));
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }, []);
  return { on, unreadable, busy, error, set, retry: retryKeepDictations };
}
