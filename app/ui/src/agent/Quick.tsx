import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type FormEvent, type KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import { ArrowLeft, CircleAlert, Mic, NotebookPen, Timer, Users } from "lucide-react";
import { newNote, openChat, openJob, startMeetingNotes, startTimer, talk } from "./actions";
import { chatSend } from "./chat/chatApi";
import { sendRefusalKey } from "./chat/sendRefusal";
import { whenLabel } from "./chat/chatWhen";
import { jobStop } from "./jobsApi";
import { Isolated } from "./Isolated";
import { cleanSummary } from "./text";
import { useQuick, type QuickChat } from "./quickData";

type Props = {
  /** Grows with every agent event: read again. */
  tick: number;
  /** Close; `focusIcon` puts focus back on the icon. */
  onClose: (focusIcon: boolean) => void;
  /** An action succeeded: the character nods. */
  onDone: () => void;
  /** A task was stopped: the character shakes. */
  onStopped: () => void;
};

const PRESETS = [5, 10, 25];
const RECENT = 3;

type Result = { ok: true } | { ok: false; error: string };

/**
 * The quick select that unfolds from the character: the current task, the latest chats and four
 * actions. It never approves anything (d233): a chat that needs a yes is only opened.
 */
export function Quick({ tick, onClose, onDone, onStopped }: Props) {
  const { t } = useTranslation();
  const [page, setPage] = useState<"main" | "timer">("main");
  const [read, readAgain] = useQuick(tick);
  const [failed, setFailed] = useState(false);
  const [refused, setRefused] = useState<string | null>(null);
  const [text, setText] = useState("");
  const [sending, setSending] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const timerTile = useRef<HTMLButtonElement>(null);
  const backToTimer = useRef(false);

  const controls = () =>
    Array.from(root.current?.querySelectorAll<HTMLElement>("button, input") ?? []).filter((e) => !(e as HTMLButtonElement).disabled);

  // vc-dl-agent-icon-M1: nothing that opens the microphone ever has the focus by default, so a second
  // Enter can't start a take. Until the read is in, the focus waits on the dialog itself.
  const landing = useRef(true);
  // On open and on each page change, focus is inside; back from the timer page it is on Timer again.
  useEffect(() => {
    if (page === "timer") controls()[0]?.focus();
    else if (backToTimer.current) {
      backToTimer.current = false;
      timerTile.current?.focus();
    } else root.current?.focus();
  }, [page]);
  useLayoutEffect(() => {
    const at = document.activeElement;
    if (landing.current && read !== undefined) {
      landing.current = false;
      if (at === root.current) controls().find((c) => c.dataset.tile !== "talk")?.focus();
    } else if (!at || at === document.body) {
      // What had the focus left with the last read: keep it here, or Escape goes nowhere.
      root.current?.focus();
    }
  }, [read]);
  // After Stop or an ask the control used is gone, or is now another task's: land again.
  const land = () => {
    landing.current = true;
    root.current?.focus();
    readAgain();
  };

  const back = () => {
    backToTimer.current = true;
    setPage("main");
  };

  const run = async (p: Promise<Result>, then?: () => void) => {
    setFailed(false);
    setRefused(null);
    const r = await p;
    if (!r.ok) return setFailed(true);
    onClose(true);
    then?.();
  };
  // Opening a chat or a job brings the main window forward, so focus doesn't return to the icon.
  const go = async (p: Promise<Result>) => {
    setFailed(false);
    const r = await p;
    if (r.ok) onClose(false);
    else setFailed(true);
  };

  const ask = async (e: FormEvent) => {
    e.preventDefault();
    const words = text.trim();
    if (!words || sending) return;
    setSending(true);
    setRefused(null);
    setFailed(false);
    const r = await chatSend(null, words);
    setSending(false);
    if (r.status === "error") return setRefused(t(sendRefusalKey(String(r.error))));
    setText("");
    land();
  };

  const stop = async (job: string) => {
    setFailed(false);
    const r = await jobStop(job);
    if (r.status === "error") return setFailed(true);
    onStopped();
    land();
  };

  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key === "Escape") {
      e.preventDefault();
      if (page === "timer") back();
      else onClose(true);
      return;
    }
    // In the text box the caret keeps Left, Right, Home and End; Up and Down still move on.
    const typing = (e.target as HTMLElement).tagName === "INPUT";
    const step: Record<string, number> = typing
      ? { ArrowDown: 1, ArrowUp: -1 }
      : { ArrowDown: 1, ArrowRight: 1, ArrowUp: -1, ArrowLeft: -1 };
    const list = controls();
    if (!list.length) return;
    let to: number | null = null;
    const at = list.indexOf(document.activeElement as HTMLElement);
    // From the dialog itself, Down starts at the first and Up at the last.
    if (e.key in step) to = at < 0 ? (step[e.key] > 0 ? 0 : -1) : at + step[e.key];
    else if (!typing && e.key === "Home") to = 0;
    else if (!typing && e.key === "End") to = list.length - 1;
    if (to === null) return;
    e.preventDefault();
    list[(to + list.length) % list.length].focus();
  };

  const task = read?.running[0];
  const more = read ? read.running.length - 1 : 0;
  const status = (c: QuickChat) =>
    c.status === "done"
      ? t("agent.quick.done", { when: whenLabel(c.at, new Date(), t) })
      : t(`agent.quick.${c.status}`);

  const tiles = [
    { id: "talk", label: t("agent.quick.talkLabel"), text: t("agent.quick.talk"), icon: Mic, tile: "agent", run: () => void run(talk()) },
    { id: "note", label: t("agent.wheel.newNote"), text: t("agent.quick.note"), icon: NotebookPen, tile: "home", run: () => void run(newNote(), onDone) },
    { id: "timer", label: t("agent.wheel.startTimer"), text: t("agent.quick.timer"), icon: Timer, tile: "pink", run: () => setPage("timer") },
    { id: "meeting", label: t("agent.wheel.startMeeting"), text: t("agent.quick.meeting"), icon: Users, tile: "meetings", run: () => void run(startMeetingNotes(), onDone) },
  ];

  return (
    <div ref={root} className="agent-quick" role="dialog" tabIndex={-1} aria-label={t("agent.wheel.label")} data-page={page} data-hit onKeyDown={onKeyDown}>
      {page === "main" ? (
        <>
          {task ? (
            <section className="agent-quick__task" data-area="agent">
              <small>{task.waiting ? t("agent.quick.needs_you") : t("agent.quick.working")}</small>
              <b dir="auto">
                <Isolated text={cleanSummary(task.title).text} />
              </b>
              {task.step_failed && (
                <small className="agent-quick__failed">
                  <CircleAlert size={14} aria-hidden />
                  {t("agent.quick.stepFailed")}
                </small>
              )}
              {task.step && (
                <p className="agent-quick__step" data-live={!task.waiting || undefined} dir="auto">
                  <span className="agent-quick__words">
                    <Isolated text={cleanSummary(task.step).text} />
                  </span>
                </p>
              )}
              {more > 0 && <small>{t("agent.quick.more", { count: more })}</small>}
              <div className="agent-quick__row">
                <button type="button" onClick={() => void go(task.thread ? openChat(task.thread) : openJob(task.job))}>
                  {t("agent.quick.openChat")}
                </button>
                <button type="button" onClick={() => void stop(task.job)}>
                  {t("agent.quick.stop")}
                </button>
              </div>
            </section>
          ) : read !== undefined ? (
            <section className="agent-quick__idle">
              <div className="agent-quick__row">
                <b>{read ? t("agent.quick.nothing") : t("agent.quick.unread")}</b>
                <button type="button" onClick={() => void go(openChat(null))}>
                  {t("agent.quick.openChat")}
                </button>
              </div>
              {read && (
                <form onSubmit={(e) => void ask(e)}>
                  <input
                    type="text"
                    dir="auto"
                    value={text}
                    onChange={(e) => setText(e.target.value)}
                    aria-label={t("agent.quick.ask")}
                    placeholder={t("agent.quick.ask")}
                  />
                </form>
              )}
            </section>
          ) : null}

          {!!read?.recent.length && (
            <ul className="agent-quick__recent" aria-label={t("agent.quick.recent")}>
              {read.recent.slice(0, RECENT).map((c) => (
                <li key={c.thread}>
                  <button type="button" onClick={() => void go(openChat(c.thread))}>
                    <i data-status={c.status} aria-hidden />
                    <span className="agent-quick__title" dir="auto">
                      <Isolated text={cleanSummary(c.title).text} />
                    </span>
                    <span className="agent-quick__status">{status(c)}</span>
                  </button>
                </li>
              ))}
            </ul>
          )}

          <div className="agent-quick__tiles">
            {tiles.map((tile, i) => (
              <button
                key={tile.id}
                ref={tile.id === "timer" ? timerTile : undefined}
                type="button"
                data-tile={tile.id}
                aria-label={tile.label}
                style={{ "--i": i } as CSSProperties}
                onClick={tile.run}
              >
                <span className="w-tile agent-quick__tile" data-tile={tile.tile} aria-hidden>
                  <tile.icon size={22} strokeWidth={2} />
                </span>
                {tile.text}
              </button>
            ))}
          </div>
        </>
      ) : (
        <div className="agent-quick__timer" role="group" aria-label={t("agent.wheel.startTimer")}>
          <p aria-hidden>{t("agent.wheel.startTimer")}</p>
          <div className="agent-quick__tiles">
            {PRESETS.map((m, i) => (
              <button
                key={m}
                type="button"
                aria-label={t("agent.wheel.minutes", { count: m })}
                style={{ "--i": i } as CSSProperties}
                onClick={() => void run(startTimer(m, t("agent.wheel.timerLabel", { count: m })), onDone)}
              >
                <span className="w-tile agent-quick__tile agent-quick__num" data-tile="pink" aria-hidden>
                  {m}
                </span>
              </button>
            ))}
            <button type="button" style={{ "--i": PRESETS.length } as CSSProperties} onClick={back}>
              <span className="w-tile agent-quick__tile" data-tile="settings" aria-hidden>
                <ArrowLeft size={22} strokeWidth={2} />
              </span>
              {t("agent.wheel.back")}
            </button>
          </div>
        </div>
      )}
      {(failed || refused) && (
        <p className="agent-quick__error" role="alert" dir="auto">
          {refused ?? t("agent.wheel.failed")}
        </p>
      )}
    </div>
  );
}
