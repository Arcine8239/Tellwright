import { useId, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import type { RequestRow } from "@/bindings";
import { Button, EmptyState } from "../../design/primitives";
import { Line } from "../../design/line/Line";
import { AnswerMarkdown } from "../AnswerMarkdown";
import { LiveStep, StepRow } from "../Jobs";
import { placeAsks, type JobStep } from "../jobModel";
import { LearnedLines, useLessons } from "../Lessons";
import type { Lesson } from "../lessonsApi";
import { ChatTable } from "./ChatTable";
import { parseAnswer } from "./pipeTable";
import "./chat.css";

export interface ChatTurn {
  /** The job this message started. */
  id: string;
  user: string;
  at: string;
  state: "working" | "waiting" | "done" | "failed" | "stopped";
  /** The agent's answer, in the page's markdown subset plus pipe tables. */
  answer?: string;
  steps: JobStep[];
  asks: RequestRow[];
  /** Why it failed, in words (state "failed"). */
  error?: string;
  /** Waiting at its spending limit ("Continue?"), not on an ask. */
  paused?: boolean;
}

export interface ChatThreadProps {
  title: string;
  turns: ChatTurn[];
  /** The page's own card for an ask (the same one the Jobs tab draws), so there is never a second card. */
  renderAsk: (ask: RequestRow, inStep?: boolean) => ReactNode;
  onRetry: (turnId: string) => void;
  /** The answer to a paused turn's "Continue?". */
  onContinue?: (turnId: string) => void;
  onStop?: (turnId: string) => void;
  /** The page opens the dialog, then the exact card. `index` counts the tables of that answer from 0. */
  onSaveCsv?: (turnId: string, index: number, order?: number[]) => void;
  onSaveNote?: (turnId: string, index: number, order?: number[]) => void;
  /** A dictation paste or restore is in flight: Copy waits (d240). */
  copyBlocked?: boolean;
  /** The chat is long enough that a new one answers better. */
  ceiling?: boolean;
  onNew?: () => void;
}

/** The thread: a document, not bubbles. Your message, the agent's answer, the steps one fold away. */
export function ChatThread({ title, turns, renderAsk, onRetry, onContinue, onStop, onSaveCsv, onSaveNote, copyBlocked, ceiling, onNew }: ChatThreadProps) {
  const { t } = useTranslation();
  const last = turns[turns.length - 1];
  // One read of the lessons for the whole thread, again when a turn's job changes.
  const learned = useLessons(turns.map((x) => `${x.id}:${x.state}`).join());
  const status = last?.state === "waiting" ? t("agent.chat.thread.needsYou") : last?.state === "working" ? t("agent.chat.thread.working") : "";

  return (
    <section className="th" aria-labelledby="chat-thread-title">
      <h1 id="chat-thread-title" className="th-title" tabIndex={-1} dir="auto">
        {title}
      </h1>
      <p className="sr-only" role="status" data-thread-status="">
        {status}
      </p>

      {turns.length === 0 ? (
        <EmptyState title={t("agent.chat.thread.emptyTitle")} body={t("agent.chat.thread.emptyBody")} />
      ) : (
        <div className="th-turns">
          {turns.map((turn) => (
            <Turn
              key={turn.id}
              turn={turn}
              renderAsk={renderAsk}
              onRetry={onRetry}
              onContinue={onContinue}
              onStop={onStop}
              onSaveCsv={onSaveCsv}
              onSaveNote={onSaveNote}
              copyBlocked={copyBlocked}
              lessons={learned.rows.filter((l) => l.job === turn.id)}
              reloadLessons={learned.reload}
            />
          ))}
        </div>
      )}

      {ceiling && (
        <p className="th-ceiling">
          {t("agent.chat.thread.ceiling")}{" "}
          {onNew && (
            <Button size="sm" variant="secondary" onClick={onNew}>
              {t("agent.chat.list.new")}
            </Button>
          )}
        </p>
      )}
    </section>
  );
}

function Turn({
  turn,
  renderAsk,
  onRetry,
  onSaveCsv,
  onSaveNote,
  copyBlocked,
  onContinue,
  onStop,
  lessons,
  reloadLessons,
}: Pick<ChatThreadProps, "renderAsk" | "onRetry" | "onContinue" | "onStop" | "onSaveCsv" | "onSaveNote" | "copyBlocked"> & {
  turn: ChatTurn;
  /** What this turn's job learned. */
  lessons: Lesson[];
  reloadLessons: () => void;
}) {
  const { t } = useTranslation();
  const foldId = useId();
  const [own, setOwn] = useState<boolean | null>(null);
  const placed = placeAsks(turn.steps, turn.asks);
  // An ask waiting inside a step keeps its fold open: what needs the user's yes is never folded away.
  const forced = placed.at.size > 0;
  const open = forced || (own ?? false);
  const cards = (list: RequestRow[], inStep = false) => <ul className="agent-list">{list.map((a) => renderAsk(a, inStep))}</ul>;
  // A card the user has already answered (a saved file) stays where it was, without "Waiting for you".
  const answered = placed.rest.filter((a) => (a as { answered?: boolean }).answered);
  const waiting = placed.rest.filter((a) => !(a as { answered?: boolean }).answered);

  let tables = 0;
  const body = turn.answer
    ? parseAnswer(turn.answer).map((seg, i) => {
        if (seg.kind === "text") {
          return seg.text.trim() ? (
            <div key={i} className="th-prose aj-md" dir="auto">
              <AnswerMarkdown text={seg.text} />
            </div>
          ) : null;
        }
        const index = tables++;
        return (
          <ChatTable
            key={i}
            table={seg.table}
            copyBlocked={copyBlocked}
            onSaveCsv={onSaveCsv ? (order) => onSaveCsv(turn.id, index, order) : undefined}
            onSaveNote={onSaveNote ? (order) => onSaveNote(turn.id, index, order) : undefined}
          />
        );
      })
    : null;

  return (
    <>
      <article className="th-user" aria-label={t("agent.chat.thread.you")}>
        <p className="th-message" data-message="" dir="auto">
          {turn.user}
        </p>
      </article>

      <article className="th-agent" aria-label={t("agent.chat.thread.agent")} data-state={turn.state}>
        {turn.state === "working" && (
          <p className="th-working">
            <span className="th-working__line" role="status" aria-label={t("agent.chat.thread.workingLabel")}>
              <Line state="thinking" label="" height={14} />
            </span>{" "}
            {t("agent.chat.thread.workingOnIt")}
          </p>
        )}
        {/* While it works, what it is doing is seen without opening the steps. */}
        {turn.state === "working" && <LiveStep steps={turn.steps} />}
        {body}
        {turn.state === "stopped" && <p className="th-note">{t("agent.chat.thread.stopped")}</p>}
        {turn.paused && (
          <div className="th-paused" tabIndex={-1}>
            <p>{t("agent.chat.thread.paused")}</p>
            <p className="th-note">{t("agent.jobs.ceilingNote")}</p>
            <div className="th-paused__actions">
              <Button size="sm" variant="primary" onClick={() => onContinue?.(turn.id)}>
                {t("agent.jobs.continue")}
              </Button>
              <Button size="sm" variant="secondary" onClick={() => onStop?.(turn.id)}>
                {t("agent.chat.composer.stop")}
              </Button>
            </div>
          </div>
        )}
        {turn.state === "failed" && (
          <div className="th-failed" role="alert">
            <p>{turn.error || t("agent.chat.thread.failedFallback")}</p>
            <Button size="sm" variant="secondary" onClick={() => onRetry(turn.id)}>
              {t("agent.chat.list.retry")}
            </Button>
          </div>
        )}

        {turn.steps.length > 0 && (
          <div className="th-steps">
            {!forced && (
              <button type="button" className="agent-link" aria-expanded={open} aria-controls={foldId} onClick={() => setOwn(!open)}>
                {t(open ? "agent.chat.thread.hideSteps" : "agent.chat.thread.showSteps", { count: turn.steps.length })}
              </button>
            )}
            {open && (
              <ol id={foldId} className="aj-timeline">
                {turn.steps.map((s, i) => (
                  <StepRow
                    key={`${s.seq}-${i}`}
                    step={s}
                    all={false}
                    live={(turn.state === "working" || turn.state === "waiting") && i === turn.steps.length - 1}
                    asks={placed.at.has(i) ? cards(placed.at.get(i)!, true) : undefined}
                    askRules={placed.at.get(i)?.map((a) => a.rule ?? null)}
                  />
                ))}
              </ol>
            )}
          </div>
        )}

        {waiting.length > 0 && (
          <section className="aj-waiting-end" aria-label={t("agent.jobs.waitingHere")}>
            <h3 className="agent-subhead">{t("agent.jobs.waitingHere")}</h3>
            {cards(waiting)}
          </section>
        )}
        {answered.length > 0 && cards(answered)}
        <LearnedLines rows={lessons} reload={reloadLessons} />
      </article>
    </>
  );
}
