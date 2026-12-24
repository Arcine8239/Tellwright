import { useEffect, useLayoutEffect, useRef } from "react";
import { commands, events } from "@/bindings";
import type { SidebarSection } from "@/components/Sidebar";
import type { DictationPage } from "./routes/dictation";

/** Where a tray item sends the main window: a sidebar section, for Dictation its page, for a job's notice the job. */
export type MainTarget = { section: SidebarSection; page?: DictationPage; job?: string };

// t6 tray-followups (Dict Backend 42c41b2): the keys the core sends, as "section" or
// "section/page". "dictation/models" is where a model that didn't load is fixed (CoS ruling).
const TARGETS: Record<string, MainTarget> = {
  dashboard: { section: "dashboard" },
  general: { section: "general" },
  // The Advanced page is gone; its one setting is in General.
  advanced: { section: "general" },
  "dictation/models": { section: "dictation", page: "models" },
  // t6-20: a keybind Windows refused is changed here.
  "dictation/keybinds": { section: "dictation", page: "keybinds" },
  // t6-24: the tray's agent items and the agent keybind (the core's agent::PAGE), vc-t6-24-M1.
  agent: { section: "agent" },
  // vc-hunt-M3: the tray's meeting-error line opens Meetings.
  meetings: { section: "meetings" },
};

/** The page for a key the core sent, or null for anything this UI doesn't know. */
export const parseMainSection = (raw: string | null | undefined): MainTarget | null => {
  // t6-31: a job's notice (finished, or needing your OK) sends "agent/job/<id>".
  const job = raw != null ? /^agent\/job\/([^/]+)$/.exec(raw) : null;
  if (job) return { section: "agent", job: job[1] };
  return raw != null && Object.prototype.hasOwnProperty.call(TARGETS, raw) ? TARGETS[raw] : null;
};

/**
 * Opens the page a tray item asked for: on start (the window may have been created for it), and
 * each time the core sends the main-section event to a running window. An event that lands first
 * is newer than whatever the startup read returns, so that read is then dropped. The core also
 * keeps each ask for a window that isn't up yet, so a running window that followed the event takes
 * that kept copy too (t6 tray-followups L2); otherwise the next start would jump to it once.
 */
/**
 * The startup take in flight. takeMainSection consumes the ask, and StrictMode (dev builds) runs the
 * effect twice, so both runs share one take; the run still mounted when it answers uses it and
 * clears it, so a later mount asks again (t6-vf-206).
 */
let startupTake: ReturnType<typeof commands.takeMainSection> | null = null;

export const useMainSection = (onOpen: (target: MainTarget) => void) => {
  const open = useRef(onOpen);
  useLayoutEffect(() => {
    open.current = onOpen;
  });

  useEffect(() => {
    let live = true;
    let heard = false;
    const go = (raw: string | null | undefined) => {
      const target = parseMainSection(raw);
      if (live && target) open.current(target);
    };
    const unlisten = events.mainSection.listen((e) => {
      // An event with a key this UI doesn't know opens nothing, so it doesn't cancel the startup
      // take's page either (t6-vf-207).
      if (parseMainSection(e.payload.section)) heard = true;
      go(e.payload.section);
      commands.takeMainSection().catch(() => {});
    });
    const take = (startupTake ??= commands.takeMainSection());
    take
      .then((r) => {
        if (!live) return;
        if (startupTake === take) startupTake = null;
        if (!heard && r.status === "ok") go(r.data);
      })
      .catch(() => {
        if (startupTake === take) startupTake = null;
      });
    return () => {
      live = false;
      unlisten.then((f) => f()).catch(() => {});
    };
  }, []);
};
