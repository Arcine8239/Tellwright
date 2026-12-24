import { useEffect, useState, type CSSProperties } from "react";
import { useTranslation } from "react-i18next";
import { Phone, Users } from "lucide-react";
import { meetingLength, MeetingStatusDot, failureOf } from "./MeetingMeta";
import { groupByDay, type DayGroup } from "./days";
import { People } from "./People";
import { Group, Row, Tile, type TileArea } from "@/design/primitives";
import type { MeetingRow } from "@/bindings";

interface MeetingListProps {
  rows: MeetingRow[];
  onOpen: (id: number) => void;
}

// A tile's colour says which meeting it is, never how it stands.
const TILES: TileArea[] = ["meetings", "dictation", "home", "pink", "agent", "teal"];

// The rows come in one after another the first time the list is shown, then they are just there.
let shownOnce = false;
const STAGGERED = 8;

/** The meetings, newest first (the caller sorts), by day. Arrow keys move between them. */
export const MeetingList = ({ rows, onOpen }: MeetingListProps) => {
  const { t, i18n } = useTranslation();
  const time = new Intl.DateTimeFormat(i18n.language, { hour: "numeric", minute: "2-digit" });
  const date = new Intl.DateTimeFormat(i18n.language, { weekday: "short", day: "numeric", month: "short", year: "numeric" });
  const heading = (g: DayGroup<MeetingRow>) => (g.day === "date" ? date.format(g.date!) : t(`meetings.day.${g.day}`));
  const [entering] = useState(() => !shownOnce);
  useEffect(() => {
    shownOnce = true;
  }, []);
  return (
    <nav aria-label={t("meetings.listLabel")} className="meetings-list">
      {groupByDay(rows).map((group) => (
        <Group key={group.key} title={heading(group)}>
          <ul>
            {group.rows.map((row) => {
              const i = rows.indexOf(row);
              const at = new Date(row.started_at);
              return (
                <li key={row.id}>
                  <Row
                    data-meeting-id={row.id}
                    data-enter={(entering && i < STAGGERED) || undefined}
                    style={{ "--i": i } as CSSProperties}
                    onClick={() => onOpen(row.id)}
                    onKeyDown={(e) => {
                      const step = e.key === "ArrowDown" ? 1 : e.key === "ArrowUp" ? -1 : 0;
                      const next = rows[i + step];
                      if (!step || !next) return;
                      e.preventDefault();
                      document.querySelector<HTMLButtonElement>(`[data-meeting-id="${next.id}"]`)?.focus();
                    }}
                    tile={
                      <Tile area={TILES[Math.abs(row.id) % TILES.length]!}>
                        {row.people?.length ? <Users aria-hidden /> : <Phone aria-hidden />}
                      </Tile>
                    }
                    title={row.title || t("meetings.untitled")}
                    sub={
                      <>
                        {row.people?.length ? (
                          <span>
                            <People names={row.people} />
                          </span>
                        ) : (
                          row.platform && <span>{t(`meetings.platform.${row.platform}`)}</span>
                        )}
                        <MeetingStatusDot status={row.status} failure={failureOf(row)} />
                      </>
                    }
                    end={
                      <>
                        <span>{Number.isNaN(at.getTime()) ? "" : time.format(at)}</span>
                        <span data-testid="meeting-length">{meetingLength(row)}</span>
                      </>
                    }
                  />
                </li>
              );
            })}
          </ul>
        </Group>
      ))}
    </nav>
  );
};
