import React from "react";
import { useTranslation } from "react-i18next";
import { LogLevelSelector } from "./LogLevelSelector";
import { LiveLogViewer } from "./LiveLogViewer";
import { SettingsGroup } from "../../ui/SettingsGroup";
import { WhatsNewPreview } from "./WhatsNewPreview";
import { KeyboardDiagnostic } from "./KeyboardDiagnostic";

export const DebugSettings: React.FC = () => {
  const { t } = useTranslation();

  return (
    <div className="w-full space-y-6">
      <SettingsGroup title={t("settings.debug.title")}>
        <LogLevelSelector grouped={true} />
        <WhatsNewPreview descriptionMode="tooltip" grouped={true} />
        {/* Whisper drops the upstream onboarding and model migration: both download from the upstream catalog. */}
        {/* No sound theme, paste delays, reliable paste or recording buffer: nothing reads them. */}
        {/* D1-FLOW, d149: no language detection window or word correction threshold; both tuned
            the old speech engine, which is gone. */}
        <KeyboardDiagnostic />
        <LiveLogViewer descriptionMode="tooltip" grouped={true} />
      </SettingsGroup>
    </div>
  );
};
