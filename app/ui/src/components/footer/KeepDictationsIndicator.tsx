import React from "react";
import { useTranslation } from "react-i18next";
import { useKeepDictations } from "../../app/keepDictations";

/**
 * While the user keeps their last dictations (Settings › General › Privacy), the panel's top edge says so, with
 * a way to stop right there. Turning it off deletes every kept dictation, as in Settings. Nothing
 * shows while it's off.
 */
export const KeepDictationsIndicator: React.FC = () => {
  const { t } = useTranslation();
  const { on, unreadable, busy, set, retry } = useKeepDictations();
  // vc-kd-L1: if the core couldn't say, the footer says that (it may be on), never nothing.
  if (unreadable)
    return (
      <div data-testid="keep-dictations-unknown" className="flex items-center gap-2 text-w-ink-soft">
        <span>{t("footer.keepDictations.unknown")}</span>
        <button type="button" className="w-btn w-btn--ghost w-btn--sm" onClick={retry}>
          {t("footer.keepDictations.retry")}
        </button>
      </div>
    );
  if (on !== true) return null;
  return (
    <div data-testid="keep-dictations-indicator" className="flex items-center gap-2 text-w-ink-soft">
      <span className="size-1.5 rounded-full bg-w-amber" aria-hidden />
      <span>{t("footer.keepDictations.on")}</span>
      <button type="button" className="w-btn w-btn--ghost w-btn--sm" disabled={busy} onClick={() => void set(false)}>
        {t("footer.keepDictations.turnOff")}
      </button>
    </div>
  );
};
