import React from "react";
import { useTranslation } from "react-i18next";
import { ToggleSwitch } from "../ui/ToggleSwitch";
import { SettingContainer } from "../ui/SettingContainer";
import { useKeepDictations } from "../../app/keepDictations";

/**
 * "Keep my last dictations for 7 days to help fix mistakes" (CoS ruling on VB LM-M2). Off by
 * default; only this click turns it on, and turning it off deletes every kept dictation at once.
 * What it keeps and for how long is said under it, not in a tooltip.
 */
export const KeepDictations: React.FC<{ grouped?: boolean }> = ({ grouped = false }) => {
  const { t } = useTranslation();
  const { on, unreadable, busy, error, set, retry } = useKeepDictations();
  // vc-kd-L1: a setting the core couldn't report is never shown as off.
  if (unreadable)
    return (
      <SettingContainer
        title={t("settings.privacy.keepDictations.label")}
        description={t("settings.privacy.keepDictations.description")}
        descriptionMode="inline"
        grouped={grouped}
      >
        <div className="flex items-center gap-3">
          <span className="text-w-small text-w-ink-soft">{t("settings.privacy.keepDictations.unknown")}</span>
          <button type="button" className="w-btn w-btn--secondary w-btn--sm" onClick={retry}>
            {t("settings.privacy.keepDictations.retry")}
          </button>
        </div>
      </SettingContainer>
    );
  return (
    <>
      <ToggleSwitch
        checked={on === true}
        onChange={(next) => void set(next)}
        isUpdating={busy || on === null}
        label={t("settings.privacy.keepDictations.label")}
        description={t("settings.privacy.keepDictations.description")}
        descriptionMode="inline"
        grouped={grouped}
      />
      {error && (
        <p role="alert" className="px-4 pb-3 text-w-small text-w-danger">
          {t("settings.privacy.keepDictations.failed", { error })}
        </p>
      )}
    </>
  );
};
