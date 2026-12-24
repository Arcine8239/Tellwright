// d264 zoom-5 (CL 1.1, the keyboard twin of the card): the call the core has detected, offered in Meetings as
// "Record this Zoom meeting" while it lasts. call_detected_get -> { id, display } | null is the detector's cached
// value (no window walk); MeetingEvent CallDetectionChanged {app} says when it changes, so nothing polls (Operator
// zoom-3). No pid or monitor is ever exposed. By name until the bindings carry them; any failure (an older core) reads
// as no call.
import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { CallAppInfo } from "@/overlay/callPrompt";
import { useMeetingEvents } from "./api";

const asApp = (r: unknown): CallAppInfo | null => {
  const o = r as Partial<CallAppInfo> | null;
  return o && typeof o.id === "string" && o.id && typeof o.display === "string" && o.display ? { id: o.id, display: o.display } : null;
};

export async function detectedCall(): Promise<CallAppInfo | null> {
  try {
    return asApp(await invoke("call_detected_get"));
  } catch {
    return null;
  }
}

/** Starts the recording of the detected call (the same command as the card's Record). Resolves the meeting id. */
export const recordDetected = (id: string) => invoke("call_record", { id }) as Promise<number>;

/** The detected call: read once when `on` (the Meetings page is open with no meeting live), then kept by the core's events. */
export function useDetectedCall(on: boolean): CallAppInfo | null {
  const [app, setApp] = useState<CallAppInfo | null>(null);
  const apply = useCallback(
    (a: CallAppInfo | null) => setApp((was) => (was?.id === a?.id && was?.display === a?.display ? was : a)),
    [],
  );
  // An event is newer than a read that was still in flight when it arrived: the late read must not undo it.
  const sawEvent = useRef(false);
  useEffect(() => {
    sawEvent.current = false;
    if (!on) return setApp(null);
    let live = true;
    void detectedCall().then((a) => live && !sawEvent.current && apply(a));
    return () => {
      live = false;
    };
  }, [on, apply]);
  useMeetingEvents(
    useCallback(
      (e) => {
        const ev = e as { type: string; app?: unknown };
        if (on && ev.type === "CallDetectionChanged") {
          sawEvent.current = true;
          apply(asApp(ev.app));
        }
      },
      [on, apply],
    ),
  );
  return app;
}
