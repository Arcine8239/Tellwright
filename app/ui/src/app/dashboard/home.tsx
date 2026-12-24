// The top of Home (Daylight): a greeting, how much needs the user, the dictation keys and the agent's
// chats that are waiting. The agent's blocks follow it (view.tsx). A row only opens its chat: an answer
// is given on the card there (d233).
import { useTranslation } from "react-i18next";
import { Bot } from "lucide-react";
import { openChat, openJob } from "@/agent/actions";
import { useQuick, type QuickRead } from "@/agent/quickData";
import { Isolated } from "@/agent/Isolated";
import { cleanSummary } from "@/agent/text";
import { Banner, Group, Kbd, PenTitle, Ring, Row, Tile } from "@/design/primitives";
import { useKeybinds } from "@/hooks/useKeybinds";

export type Need = { id: string; title: string; thread: string | null; job: string | null };

/** What waits on the user: running jobs that asked, then chats that need them; each chat once. */
export function needsOf(read: QuickRead): Need[] {
  const out: Need[] = read.running
    .filter((r) => r.waiting)
    .map((r) => ({ id: r.job, title: r.title, thread: r.thread, job: r.job }));
  const seen = new Set(out.map((n) => n.thread));
  for (const c of read.recent)
    if (c.status === "needs_you" && !seen.has(c.thread))
      out.push({ id: c.thread, title: c.title, thread: c.thread, job: null });
  return out;
}

/** Morning until noon, afternoon until six, else evening. */
export const partOfDay = (hour: number) => (hour >= 4 && hour < 12 ? "morning" : hour >= 12 && hour < 18 ? "afternoon" : "evening");

/** The sentence with a ring round how many: its digits, else its first word ("One"). */
function Ringed({ lede, count }: { lede: string; count: number }) {
  const n = String(count);
  const at = Math.max(lede.indexOf(n), 0);
  const end = lede.includes(n) ? at + n.length : lede.indexOf(" ");
  return (
    <>
      {lede.slice(0, at)}
      <span className="home-count">
        {lede.slice(at, end)}
        <Ring />
      </span>
      {lede.slice(end)}
    </>
  );
}

export function HomeTop({ now }: { now?: number }) {
  const { t } = useTranslation();
  const [read] = useQuick(0);
  const key = useKeybinds().dictation;
  const needs = read ? needsOf(read) : [];
  return (
    <div className="home-top">
      <header className="w-page__head">
        <div>
          <h1 className="w-title">
            <PenTitle shape={0}>{t(`dashboard.home.${partOfDay(new Date(now ?? Date.now()).getHours())}`)}</PenTitle>
          </h1>
          {/* Not said until the agent has answered: "nothing" would be a guess. */}
          {read && (
            <p className="w-lede">
              {needs.length === 0 ? t("dashboard.home.ledeNone") : <Ringed lede={t("dashboard.home.lede", { count: needs.length })} count={needs.length} />}
            </p>
          )}
        </div>
      </header>

      <Banner title={t("dashboard.home.press")} data-area="home">
        {/* Only the registered key: a default shown before it is read could be the wrong one. */}
        <div className="home-keys">{key && <Kbd keys={key} />}</div>
        <svg className="home-wave" viewBox="0 0 600 40" preserveAspectRatio="none" aria-hidden="true">
          <path d="M0 20Q50 2 100 20T200 20T300 20T400 20T500 20T600 20" />
          <path d="M0 20Q50 34 100 20T200 20T300 20T400 20T500 20T600 20" />
        </svg>
      </Banner>

      {needs.length > 0 && (
        <Group title={t("dashboard.home.needs")}>
          {needs.map((n) => (
            <Row
              key={n.id}
              tile={
                <Tile area="agent">
                  <Bot size={17} aria-hidden />
                </Tile>
              }
              title={
                <bdi>
                  <Isolated text={cleanSummary(n.title).text} />
                </bdi>
              }
              sub={t("dashboard.home.waiting")}
              onClick={() => void (n.thread ? openChat(n.thread) : openJob(n.job!))}
            />
          ))}
        </Group>
      )}
    </div>
  );
}
