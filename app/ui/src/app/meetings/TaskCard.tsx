import { useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { InkTick } from "@/design/primitives";
import { ipc } from "@/ipc";
import { call, logError } from "./api";
import { Notice } from "./Notice";
import { SummaryMarkdown } from "./SummaryMarkdown";
import type { SummaryTask } from "./summarySections";
import { hashTask, readTicks, writeTicks } from "./ticks";

// Before a ticked line in a copied list; the box itself says it to a screen reader.
const TICKED = "✓ ";

/** The summary's tasks, each with a tick. This PC remembers them as hashes, and the meeting's
 *  summary file gets a "[x]" on the line, so it shows them too. */
export const TaskCard = ({
  meeting,
  tasks,
  onWritten,
}: {
  meeting: number;
  tasks: SummaryTask[];
  /** The file has the new marks: the page reads the summary again, so it holds what the file does. */
  onWritten?: () => void;
}) => {
  const { t } = useTranslation();
  const id = useId();
  // The file's own marks count too: they are there after this PC's store was cleared.
  const [ticked, setTicked] = useState(
    () => new Set([...readTicks(meeting), ...tasks.filter((task) => task.marked).map((task) => hashTask(task.line))]),
  );
  const [failed, setFailed] = useState(false);
  // Ticked on this visit: only those are seen being written; earlier ones are simply there.
  const drawn = useRef(new Set<string>());
  // The writes, one task each, in the order they were asked.
  const writing = useRef(Promise.resolve());
  const written = useRef(onWritten);
  written.current = onWritten;
  const write = (line: string, done: boolean) => {
    writing.current = writing.current.then(async () => {
      try {
        await call(ipc.meeting.meetingTaskMark(meeting, line, done));
        setFailed(false);
        written.current?.();
      } catch (e) {
        logError("tick", e);
        setFailed(true);
      }
    });
  };
  // A tick this PC holds and the file lacks (made before, or a write that failed) is written on opening.
  useEffect(() => {
    for (const task of tasks) if (!task.marked && ticked.has(hashTask(task.line))) write(task.line, true);
  }, [meeting]);
  const toggle = (task: SummaryTask) => {
    const key = hashTask(task.line);
    const next = new Set(ticked);
    const done = !next.delete(key);
    if (done) {
      next.add(key);
      drawn.current.add(key);
    }
    writeTicks(meeting, next);
    setTicked(next);
    write(task.line, done);
  };
  return (
    <section className="meeting-tasks" aria-labelledby={`${id}-name`}>
      <h2 id={`${id}-name`} className="sr-only">
        {t("meetings.tasks.title")}
      </h2>
      <ul>
        {tasks.map((task, i) => {
          const key = hashTask(task.line);
          return (
            <li key={`${i}-${key}`} data-done={ticked.has(key) || undefined}>
              <span className="meeting-tasks__box">
                <input type="checkbox" checked={ticked.has(key)} onChange={() => toggle(task)} aria-labelledby={`${id}-${i}`} />
                {ticked.has(key) && (
                  <InkTick className={drawn.current.has(key) ? "meeting-tasks__tick" : "meeting-tasks__tick meeting-tasks__tick--still"} />
                )}
              </span>
              {/* Copied with the line, so a pasted list shows what is done; the box says it aloud. */}
              {ticked.has(key) && (
                <span aria-hidden className="sr-only">
                  {TICKED}
                </span>
              )}
              <div id={`${id}-${i}`} className="meeting-tasks__text">
                <SummaryMarkdown markdown={task.markdown} />
              </div>
              {task.unsure && <span className="meeting-tasks__unsure">{t("meetings.tasks.unsure")}</span>}
            </li>
          );
        })}
      </ul>
      {failed && <Notice tone="danger">{t("meetings.tasks.notWritten")}</Notice>}
    </section>
  );
};
