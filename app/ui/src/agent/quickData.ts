import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

// The quick select's one read of the core: what is running, the latest chats and
// how much waits on the user. Called by name until the generated bindings carry it, as jobsApi does.

export type QuickTask = { job: string; thread: string | null; title: string; step: string | null; step_failed?: boolean; waiting: boolean };
export type QuickStatus = "needs_you" | "working" | "done" | "failed" | "stopped";
export type QuickChat = { thread: string; title: string; status: QuickStatus; at: string };
export type QuickRead = { running: QuickTask[]; recent: QuickChat[]; waiting: number; clean_end?: boolean };

/** Null when the core can't say. */
export async function readQuick(): Promise<QuickRead | null> {
  try {
    const r = await invoke<QuickRead>("agent_quick_read");
    return r && Array.isArray(r.running) && Array.isArray(r.recent) ? r : null;
  } catch {
    return null;
  }
}

/**
 * Reads on mount and again at each new `tick`, and takes the core's `agent-quick` event, which
 * carries the read whenever it changes (a chat renamed or deleted sends no agent event). Undefined
 * until the first answer, null if it failed.
 */
export function useQuick(tick: number): [QuickRead | null | undefined, () => void] {
  const [data, setData] = useState<QuickRead | null | undefined>(undefined);
  const [again, setAgain] = useState(0);
  useEffect(() => {
    let live = true;
    void readQuick().then((r) => {
      if (live) setData(r);
    });
    return () => {
      live = false;
    };
  }, [tick, again]);
  useEffect(() => {
    const unlisten = listen<QuickRead>("agent-quick", (e) => setData(e.payload));
    return () => {
      void unlisten.then((f) => f()).catch(() => {});
    };
  }, []);
  return [data, () => setAgain((n) => n + 1)];
}
