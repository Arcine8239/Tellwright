import { useTranslation } from "react-i18next";
import { StatusDot, type ChipHue } from "@/design/primitives";
import type { MeetingRow, MeetingStatus } from "@/bindings";
import { clock } from "./model";

const HUE: Record<Exclude<MeetingStatus, "ready">, { hue: ChipHue; live: boolean }> = {
  recording: { hue: "live", live: true },
  processing: { hue: "live", live: true },
  failed: { hue: "danger", live: false },
  unfinished: { hue: "danger", live: false },
  waiting: { hue: "neutral", live: false },
};

/**
 * Why the meeting's summary failed, as the core stored it, or null (vc-hunt-L1).
 */
export const failureOf = (row: MeetingRow): string | null => row.failure ?? null;

/** Recording, writing the summary, failed or interrupted; nothing once the meeting is ready. A failed or
 *  interrupted summary's stored reason is the badge's title (vc-hunt-L1). */
export const MeetingStatusDot = ({ status, failure }: { status: MeetingStatus; failure?: string | null }) => {
  const { t } = useTranslation();
  if (status === "ready") return null;
  const dot = (
    <StatusDot hue={HUE[status].hue} live={HUE[status].live}>
      {t(`meetings.status.${status}`)}
    </StatusDot>
  );
  return failure && (status === "failed" || status === "unfinished") ? <span title={failure}>{dot}</span> : dot;
};

/** The meeting's length as m:ss or h:mm:ss, or null while it runs. */
export const meetingLength = (row: MeetingRow) =>
  row.ended_at ? clock(Date.parse(row.ended_at) - Date.parse(row.started_at)) : null;
