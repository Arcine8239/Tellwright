import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { commands } from "@/bindings";

/**
 * Agent AI's core command (t6-27 G13): agent_schedule_cancel keeps the schedule as history, cancels its
 * queued runs and emits State.
 */
const deleteSchedule = (id: number) =>
  commands.agentScheduleCancel(id).catch((e) => ({ status: "error" as const, error: String(e) }));

/**
 * Delete for one repeating job (t6-27 G13). It is the user's own action, so it asks nothing of the
 * agent's approvals: a small confirm, with Keep it focused, then the job stops for good (no undo).
 */
export function ScheduleDelete({ id, text, onDeleted }: { id: number; text: string; onDeleted: () => void }) {
  const { t } = useTranslation();
  const [asking, setAsking] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const keep = useRef<HTMLButtonElement>(null);
  const open = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (asking) keep.current?.focus();
  }, [asking]);

  const close = () => {
    setAsking(false);
    // Focus goes back to Delete, once it is on the page again.
    requestAnimationFrame(() => open.current?.focus());
  };

  const stop = async () => {
    setBusy(true);
    const r = await deleteSchedule(id);
    setBusy(false);
    setAsking(false);
    if (r.status === "ok") onDeleted();
    else setError(t("agent.scheduled.deleteFailed", { error: r.error }));
  };

  if (!asking)
    return (
      <span className="agent-delete">
        <button
          ref={open}
          type="button"
          className="agent-link"
          aria-label={t("agent.scheduled.deleteLabel", { text })}
          onClick={() => {
            setError(null);
            setAsking(true);
          }}
        >
          {t("agent.scheduled.delete")}
        </button>
        {error && (
          <span className="agent-error" role="alert">
            {error}
          </span>
        )}
      </span>
    );
  return (
    <span
      className="agent-delete agent-delete--asking"
      role="group"
      aria-label={t("agent.scheduled.confirm")}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.preventDefault();
          close();
        }
      }}
    >
      <span className="agent-delete__question">{t("agent.scheduled.confirm")}</span>
      <button ref={keep} type="button" className="w-btn w-btn--secondary" disabled={busy} onClick={close}>
        {t("agent.scheduled.keep")}
      </button>
      <button type="button" className="w-btn w-btn--danger" disabled={busy} onClick={() => void stop()}>
        {t("agent.scheduled.stop")}
      </button>
    </span>
  );
}
