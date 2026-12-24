// t6-26 G4: the user's local time, for the `now` tool and each run's system prompt. The zone is the
// OS's (Intl's resolved IANA zone), never a fixed one; tests pass a zone and a clock.

export type LocalNow = {
  /** ISO 8601 local time with its offset: 2026-12-01T05:12:30+09:00. */
  local: string;
  /** IANA zone: Asia/Tokyo. */
  timezone: string;
  weekday: string;
  /** +09:00 */
  utc_offset: string;
  /** For people: Tuesday 1 December 2026, 05:12 (Asia/Tokyo, UTC+09:00). */
  text: string;
};

/** The OS's time zone. */
export function systemTimeZone(): string {
  return Intl.DateTimeFormat().resolvedOptions().timeZone;
}

/** The time `at` (ms since the epoch) in `timeZone`. */
export function localNow(at: number, timeZone: string = systemTimeZone()): LocalNow {
  const parts = new Intl.DateTimeFormat("en-GB", {
    timeZone,
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
    hourCycle: "h23",
    weekday: "long",
    timeZoneName: "longOffset",
  }).formatToParts(new Date(at));
  const p = (type: Intl.DateTimeFormatPartTypes) => parts.find((x) => x.type === type)?.value ?? "";
  // "GMT+09:00", or "GMT" for UTC itself.
  const offset = p("timeZoneName").replace(/^GMT/, "") || "+00:00";
  const month = new Intl.DateTimeFormat("en-GB", { timeZone, month: "long" }).format(new Date(at));
  const day = String(Number(p("day")));
  return {
    local: `${p("year")}-${p("month")}-${p("day")}T${p("hour")}:${p("minute")}:${p("second")}${offset}`,
    timezone: timeZone,
    weekday: p("weekday"),
    utc_offset: offset,
    text: `${p("weekday")} ${day} ${month} ${p("year")}, ${p("hour")}:${p("minute")} (${timeZone}, UTC${offset})`,
  };
}
