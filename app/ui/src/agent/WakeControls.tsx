import { useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { Switch } from "@/design/primitives";
import { missedRun, missedSkip, missedWhen, wakeSet, type Missed } from "./wake";

/**
 * "Run scheduled jobs when work mode is off" (t6-30, decision 66): on by default. A save that fails
 * puts the switch back and says so. Hidden while the core's answer is unknown.
 */
export function WakeSetting({ wake, onWake }: { wake: boolean | null; onWake: (on: boolean) => void }) {
  const { t } = useTranslation();
  const id = useId();
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  if (wake === null) return null;
  const change = async (on: boolean) => {
    setBusy(true);
    setError(null);
    onWake(on);
    const r = await wakeSet(on);
    setBusy(false);
    if (r.status === "error") {
      onWake(!on);
      setError(t("agent.wake.failed", { error: r.error }));
    }
  };
  return (
    <div className="agent-wake">
      <div className="agent-wake__row">
        <span id={`${id}-label`} className="agent-wake__label">
          {t("agent.wake.setting")}
        </span>
        <Switch checked={wake} labelledBy={`${id}-label`} disabled={busy} onChange={(on) => void change(on)} />
      </div>
      {error && (
        <p className="agent-error" role="alert">
          {error}
        </p>
      )}
    </div>
  );
}

/**
 * Runs missed while Whisper was closed or the PC asleep (t6-30): one notice per job, above the tabs so
 * it shows whatever tab is open, each with Run now and Skip. Both are the user's own action.
 */
export function MissedNotices({ rows, onChanged }: { rows: Missed[]; onChanged: () => void }) {
  const { t, i18n } = useTranslation();
  const [gone, setGone] = useState<ReadonlySet<number>>(new Set());
  const [busy, setBusy] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  const shown = rows.filter((m) => !gone.has(m.id));
  if (shown.length === 0) return null;
  const now = new Date();
  const act = async (m: Missed, run: boolean) => {
    setBusy(m.id);
    setError(null);
    const r = await (run ? missedRun(m.id) : missedSkip(m.id));
    setBusy(null);
    if (r.status === "ok") {
      setGone((g) => new Set(g).add(m.id));
      onChanged();
    } else setError(t("agent.missed.failed", { error: r.error }));
  };
  return (
    <section className="agent-missed" aria-label={t("agent.missed.label")}>
      <ul className="agent-list">
        {shown.map((m) => (
          <li key={m.id} className="agent-row agent-missed__row">
            <span className="agent-row__main" dir="auto">
              {/* #11 (6): why it was missed when the core knows (MissedRow.reason); otherwise no cause. */}
              {t(m.reason ? `agent.missed.because.${m.reason}` : "agent.missed.notice", {
                name: m.text,
                time: missedWhen(m.dueAt, now, i18n.language),
              })}
            </span>
            <span className="agent-missed__actions">
              <button
                type="button"
                className="w-btn w-btn--secondary"
                disabled={busy !== null}
                aria-label={t("agent.missed.skipLabel", { name: m.text })}
                onClick={() => void act(m, false)}
              >
                {t("agent.missed.skip")}
              </button>
              <button
                type="button"
                className="w-btn w-btn--primary"
                disabled={busy !== null}
                aria-label={t("agent.missed.runLabel", { name: m.text })}
                onClick={() => void act(m, true)}
              >
                {t("agent.missed.run")}
              </button>
            </span>
          </li>
        ))}
      </ul>
      {error && (
        <p className="agent-error" role="alert">
          {error}
        </p>
      )}
    </section>
  );
}
