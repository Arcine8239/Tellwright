import { useTranslation } from "react-i18next";
import { failureOf, MeetingStatusDot } from "./MeetingMeta";
import { People } from "./People";
import type { MeetingRow, SpeakerRow } from "@/bindings";

/** The others in a meeting by name, as the list's rows have them: the named speakers, not the user. */
export const othersIn = (speakers: SpeakerRow[]) => [
  ...new Set(speakers.filter((s) => s.source === "page" || s.source === "voice" || s.source === "rename").map((s) => s.name)),
];

const day = (at: Date, offset: number) => {
  const d = new Date();
  d.setDate(d.getDate() - offset);
  return d.toDateString() === at.toDateString();
};

/** "Today at 10:02, 22 minutes, with Alex, Jordan and Mei", then the meeting's status when it has one. */
export const MeetingLede = ({ row, speakers, flags }: { row: MeetingRow; speakers: SpeakerRow[]; flags: number }) => {
  const { t, i18n } = useTranslation();
  const started = new Date(row.started_at);
  const format = (options: Intl.DateTimeFormatOptions) => new Intl.DateTimeFormat(i18n.language, options).format(started);
  const when = Number.isNaN(started.getTime())
    ? row.started_at
    : t("meetings.at", {
        day: day(started, 0)
          ? t("meetings.day.today")
          : day(started, 1)
            ? t("meetings.day.yesterday")
            : format({ dateStyle: "medium" }),
        time: format({ hour: "numeric", minute: "2-digit" }),
        interpolation: { escapeValue: false },
      });
  const unit = (n: number, name: "hour" | "minute") =>
    new Intl.NumberFormat(i18n.language, { style: "unit", unit: name, unitDisplay: "long" }).format(n);
  const minutes = row.ended_at ? Math.max(1, Math.round((Date.parse(row.ended_at) - Date.parse(row.started_at)) / 60_000)) : 0;
  const length = !minutes
    ? null
    : minutes < 60
      ? unit(minutes, "minute")
      : [unit(Math.floor(minutes / 60), "hour"), minutes % 60 ? unit(minutes % 60, "minute") : ""].filter(Boolean).join(" ");
  const names = othersIn(speakers);
  const rest = [row.platform && t(`meetings.platform.${row.platform}`), flags ? t("meetings.flagCount", { count: flags }) : null];

  return (
    <p className="meeting-lede">
      <span>
        {[when, length].filter(Boolean).join(", ")}
        {names.length > 0 && (
          <>
            , {t("meetings.with")} <People names={names} />
          </>
        )}
        {rest.filter(Boolean).map((part) => `, ${part}`)}
      </span>
      <MeetingStatusDot status={row.status} failure={failureOf(row)} />
    </p>
  );
};
