/** The meetings of one local day, for the list's headings. */
export interface DayGroup<T> {
  key: string;
  day: "today" | "yesterday" | "date" | "unknown";
  date: Date | null;
  rows: T[];
}

const keyOf = (d: Date) => `${d.getFullYear()}-${d.getMonth()}-${d.getDate()}`;

/** `rows` (newest first) by the local day each started, in that order; a start that can't be read goes
 *  in one last group, so no meeting leaves the list. */
export function groupByDay<T extends { started_at: string }>(rows: readonly T[], now: Date = new Date()): DayGroup<T>[] {
  const today = keyOf(now);
  const yesterday = keyOf(new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1));
  const groups = new Map<string, DayGroup<T>>();
  const unknown: T[] = [];
  for (const row of rows) {
    const date = new Date(row.started_at);
    if (Number.isNaN(date.getTime())) {
      unknown.push(row);
      continue;
    }
    const key = keyOf(date);
    const group = groups.get(key) ?? {
      key,
      day: key === today ? "today" : key === yesterday ? "yesterday" : ("date" as const),
      date,
      rows: [],
    };
    group.rows.push(row);
    groups.set(key, group);
  }
  const out = [...groups.values()];
  if (unknown.length) out.push({ key: "unknown", day: "unknown", date: null, rows: unknown });
  return out;
}
