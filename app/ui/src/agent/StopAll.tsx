import { useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { OctagonX } from "lucide-react";
import { stopAll } from "./autonomy";

/**
 * Stop all (t6-32, decision 71): a safety brake, so one press ends every running and queued job and
 * denies what's waiting, with nothing in between (vc-t6-32fe-L1). Shown while the agent is working or
 * waiting; it says how many it stopped.
 */
export function StopAll({ active }: { active: boolean }) {
  const { t } = useTranslation();
  const hint = useId();
  const [busy, setBusy] = useState(false);
  const [said, setSaid] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const stop = async () => {
    setBusy(true);
    setSaid(null);
    setError(null);
    const r = await stopAll();
    setBusy(false);
    if (r.status === "error") setError(t("agent.stop.failed", { error: r.error }));
    else setSaid(r.data > 0 ? t("agent.stop.done", { count: r.data }) : t("agent.stop.nothing"));
  };

  return (
    <div className="agent-stop">
      {active && (
        <button
          type="button"
          className="w-btn w-btn--secondary agent-stop__open"
          aria-describedby={hint}
          disabled={busy}
          onClick={() => void stop()}
        >
          <OctagonX size={15} strokeWidth={2} aria-hidden />
          {t("agent.stop.button")}
        </button>
      )}
      <span id={hint} className="sr-only">
        {t("agent.stop.hint")}
      </span>
      <p className="agent-stop__said" role="status">
        {said}
      </p>
      {error && (
        <p className="agent-error" role="alert">
          {error}
        </p>
      )}
    </div>
  );
}
