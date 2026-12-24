import React from "react";
import { useTranslation } from "react-i18next";
import { MicrophoneSelector } from "../MicrophoneSelector";
import { SettingsGroup } from "../../ui/SettingsGroup";
import { AutostartToggle } from "../AutostartToggle";
import { StartHidden } from "../StartHidden";
import { KeepDictations } from "../KeepDictations";
import { WriteNumbersAsDigits } from "../WriteNumbersAsDigits";
import { OldDictationHistory } from "../OldDictationHistory";
import { ShowTrayIcon } from "../ShowTrayIcon";

export const GeneralSettings: React.FC = () => {
  const { t } = useTranslation();
  return (
    <div className="w-full space-y-6">
      {/* D1-FLOW (CoS rulings): no Languages group. Preferred languages and Chinese script no
          longer change dictation (only the --transcribe-file CLI and model picking read them). */}
      {/* d149: no model card; the old speech engine's model choice is gone. Models live on
          Dictation › Models. */}
      <SettingsGroup title={t("settings.sound.title")}>
        <MicrophoneSelector descriptionMode="tooltip" grouped={true} />
        {/* d-M1, vb-ds-L1: no Mute while recording; no OS's dictation reads it. */}
        {/* No sound switch, output device or volume: the app plays no start or stop sound. */}
      </SettingsGroup>
      {/* d258: how dictated text is written; one switch for now, on by default. */}
      <SettingsGroup title={t("settings.dictatedText.title")}>
        <WriteNumbersAsDigits grouped={true} />
      </SettingsGroup>
      {/* Design pass 14 (CoS ruling): startup is app-wide, so it lives here only. */}
      <SettingsGroup title={t("settings.startup.title")}>
        <AutostartToggle descriptionMode="tooltip" grouped={true} />
        <StartHidden descriptionMode="tooltip" grouped={true} />
        <ShowTrayIcon descriptionMode="tooltip" grouped={true} />
      </SettingsGroup>
      {/* CoS ruling on VB LM-M2: the user's own switch for keeping their last dictations. */}
      <SettingsGroup title={t("settings.privacy.title")}>
        <KeepDictations grouped={true} />
        {/* vc-hunt-M19, d173: only while an earlier version's dictation history is still here. */}
        <OldDictationHistory grouped={true} />
        {/* Known limit of 0.4.0 (orchestrator): an old damaged copy isn't rewritten. */}
        <p className="px-4 p-2 text-w-small text-w-ink-soft">{t("settings.privacy.oldKeyLimit")}</p>
      </SettingsGroup>
    </div>
  );
};
