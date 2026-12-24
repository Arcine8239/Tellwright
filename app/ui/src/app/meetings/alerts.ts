import { useCallback } from "react";
import { useTranslation } from "react-i18next";
import type { MeetingEvent } from "@/bindings";
import { openSection } from "@/app/sectionNav";
import { notify, useNoticeStore } from "@/stores/noticeStore";
import { logError, useMeetingEvents } from "./api";

// vc-hunt-M3: a meeting's errors reach the user from any tab. While the Meetings page is mounted it
// shows them in place; otherwise they're the app's notice, whose action opens the meeting. A meeting
// asked for while the page is closed waits, parked, for the page's mount to take it (as t6-31's jobs do).
let pageOpener: ((id: number) => void) | null = null;
let parkedMeeting: number | null = null;

/** The mounted Meetings page shows meeting errors itself and opens asked-for meetings; returns the unregister. */
export const registerMeetingsPage = (open: (id: number) => void) => {
  pageOpener = open;
  return () => {
    if (pageOpener === open) pageOpener = null;
  };
};

export const takeParkedMeeting = () => {
  const id = parkedMeeting;
  parkedMeeting = null;
  return id;
};

/** Opens the Meetings tab, on meeting `id` when one is given. */
export const openMeeting = (id?: number) => {
  if (id !== undefined) {
    if (pageOpener) pageOpener(id);
    else parkedMeeting = id;
  }
  openSection("meetings");
};

/** Our copy for the core's meeting error: known causes keep their meaning; anything else gets the general message. */
export const coreErrorKey = (message: string) =>
  message.startsWith("The meeting audio wasn't saved cleanly") ? "meetings.errors.audio" : "meetings.errors.core";

const ERROR_NOTICE = "meetings/error";
const summaryNotice = (id: number) => `meetings/summary/${id}`;

/** Shows meeting errors as the app's notice while the Meetings page isn't mounted (vc-hunt-M3). App mounts it once. */
export const MeetingAlerts = () => {
  const { t } = useTranslation();
  useMeetingEvents(
    useCallback(
      (e: MeetingEvent) => {
        const { clearLocal } = useNoticeStore.getState();
        // A summary written after all (a retry) ends its failure's notice.
        if (e.type === "SummaryReady") clearLocal(summaryNotice(e.id));
        // The open page shows it in place: once, not twice.
        if (pageOpener) return;
        if (e.type === "Error") {
          logError("core", e.message);
          notify({
            title: t(coreErrorKey(e.message)),
            key: ERROR_NOTICE,
            action: {
              label: t("meetings.alerts.open"),
              onClick: () => {
                clearLocal(ERROR_NOTICE);
                openMeeting();
              },
            },
          });
        } else if (e.type === "SummaryFailed") {
          const key = summaryNotice(e.id);
          logError("summary", e.message);
          notify({
            title: t("meetings.alerts.summaryFailed"),
            detail: e.message,
            key,
            action: {
              label: t("meetings.alerts.openMeeting"),
              onClick: () => {
                clearLocal(key);
                openMeeting(e.id);
              },
            },
          });
        }
      },
      [t],
    ),
  );
  return null;
};
