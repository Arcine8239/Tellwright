import { useCallback, useEffect, useState } from "react";
import { events, type MeetingEvent, type MeetingRow, type Result } from "@/bindings";
import { ipc } from "@/ipc";
import { newestFirst } from "./model";

/** A command's data, or a thrown Error with the core's message. */
export async function call<T>(result: Promise<Result<T, string>>): Promise<T> {
  const r = await result;
  if (r.status === "ok") return r.data;
  throw new Error(r.error);
}

export const message = (e: unknown) => (e instanceof Error ? e.message : String(e));

/** Logs a failure for debugging. The screen shows our own copy, which names the problem and the fix. */
export const logError = (what: string, e: unknown) => console.warn(`meetings: ${what}:`, message(e));

/** Runs `fn` on every `meeting` event from the core. */
export function useMeetingEvents(fn: (e: MeetingEvent) => void) {
  useEffect(() => {
    const off = events.meeting.listen((e) => fn(e.payload));
    return () => void off.then((unlisten) => unlisten());
  }, [fn]);
}

/** The meetings list, newest first, refreshed on every meeting event. */
export function useMeetings() {
  const [rows, setRows] = useState<MeetingRow[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [lastEvent, setLastEvent] = useState<MeetingEvent | null>(null);

  const refresh = useCallback(async () => {
    try {
      setRows(newestFirst(await call(ipc.meeting.meetingList())));
      setError(null);
    } catch (e) {
      logError("list", e);
      setError("load");
    }
  }, []);

  useEffect(() => void refresh(), [refresh]);
  useMeetingEvents(
    useCallback(
      (e: MeetingEvent) => {
        // The notes model's state isn't a change to any meeting.
        if (e.type === "NotesModel") return;
        setLastEvent(e);
        void refresh();
      },
      [refresh],
    ),
  );

  return { rows, error, lastEvent, refresh };
}
