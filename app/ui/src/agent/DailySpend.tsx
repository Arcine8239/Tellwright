import { useEffect, useRef, useState, type FormEvent } from "react";
import { useTranslation } from "react-i18next";
import { formatUsd } from "./scheduleText";
import { spendCapSet } from "./autonomy";

// Decision 74 M3: every job together stops at $50 in all (the core's fixed limit; not a setting).
export const TOTAL_LIMIT_USD = 50;

/**
 * The agent's spending on one line (design pass 6, the approved mockup v2): today against the daily
 * cap (t6-32, decision 71; $0.50 to $50, default $5, reset at local midnight) and every job's total
 * against the $50 limit, then Change cap. The core checks the cap's range and says why it refuses.
 */
export function DailySpend({
  today,
  cap,
  total,
  onChanged,
}: {
  today: number | undefined;
  cap: number | undefined;
  total: number | undefined;
  onChanged: () => void;
}) {
  const { t, i18n } = useTranslation();
  const [editing, setEditing] = useState(false);
  const [value, setValue] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const input = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (editing) input.current?.focus();
  }, [editing]);

  if (today === undefined || cap === undefined) return null;
  const money = (usd: number) => formatUsd(usd, i18n.language);
  const reached = cap > 0 && today >= cap;

  const save = async (e: FormEvent) => {
    e.preventDefault();
    const usd = Number(value);
    setBusy(true);
    setError(null);
    const r = await spendCapSet(usd);
    setBusy(false);
    if (r.status === "error") setError(r.error);
    else {
      setEditing(false);
      onChanged();
    }
  };

  return (
    <div className="agent-spend" data-reached={reached || undefined}>
      <p className="agent-spend__line" data-testid="agent-spend">
        <span>
          {reached ? t("agent.spent.capReached", { cap: money(cap) }) : t("agent.spent.today", { amount: money(today), cap: money(cap) })}
          {total !== undefined && ` · ${t("agent.spent.total", { amount: money(total), limit: money(TOTAL_LIMIT_USD) })}`}
        </span>
        {!editing && (
          <button
            type="button"
            className="agent-link"
            onClick={() => {
              setValue(String(cap));
              setError(null);
              setEditing(true);
            }}
          >
            {t("agent.spent.change")}
          </button>
        )}
      </p>
      {editing && (
        <form className="agent-spend__edit" onSubmit={(e) => void save(e)}>
          <span className="agent-spend__dollar" aria-hidden>
            $
          </span>
          <input
            ref={input}
            type="number"
            inputMode="decimal"
            // No native min/max/step: the core checks the range and says why in a plain sentence.
            step="any"
            className="agent-spend__input"
            aria-label={t("agent.spent.capLabel")}
            aria-describedby={error ? "agent-spend-error" : undefined}
            value={value}
            onChange={(e) => setValue(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape") setEditing(false);
            }}
          />
          <button type="submit" className="w-btn w-btn--primary" disabled={busy || value.trim() === ""}>
            {t("agent.spent.save")}
          </button>
          <button type="button" className="w-btn w-btn--secondary" disabled={busy} onClick={() => setEditing(false)}>
            {t("agent.spent.cancel")}
          </button>
          {error && (
            <p id="agent-spend-error" className="agent-error" role="alert">
              {error}
            </p>
          )}
        </form>
      )}
    </div>
  );
}
