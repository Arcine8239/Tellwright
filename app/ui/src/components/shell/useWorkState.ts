// Work mode as the core has it: its `work-mode` event, and one read for what was already true.
import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export type WorkState = "Off" | "Loading" | "On";

/** state null: not known (the read failed or hasn't answered). failed: why the last start fell back to Off. */
export function useWorkState(): { state: WorkState | null; failed: string | null } {
  const [state, setState] = useState<WorkState | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    let heard = false;
    const off = listen<{ state?: unknown; error?: unknown } | null>("work-mode", ({ payload }) => {
      const next = payload?.state;
      if (!live || (next !== "Off" && next !== "Loading" && next !== "On")) return;
      heard = true;
      setState(next);
      setFailed(next === "Off" && typeof payload?.error === "string" ? payload.error : null);
    }).catch(() => () => {});
    // An event that came first is newer than this answer. work_mode_get would count a load as on.
    void invoke<unknown>("work_mode_state")
      .then((s) => {
        if (live && !heard && (s === "Off" || s === "Loading" || s === "On")) setState(s);
      })
      .catch(() => {});
    return () => {
      live = false;
      void off.then((unlisten) => unlisten());
    };
  }, []);
  return { state, failed };
}
