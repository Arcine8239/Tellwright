import React from "react";
import { useTranslation } from "react-i18next";
import { ToggleSwitch } from "../ui/ToggleSwitch";
import { useSettings } from "../../hooks/useSettings";

interface WriteNumbersAsDigitsProps {
  descriptionMode?: "inline" | "tooltip";
  grouped?: boolean;
}

/**
 * d258: spoken numbers are typed as digits. One setting, AppSettings.write_numbers_as_digits, kept
 * by the core; a settings file written before it existed has no key and reads on, so an absent value
 * here is on too. The rule itself lives in whisper-ai (numbers::to_digits).
 */
export const WriteNumbersAsDigits: React.FC<WriteNumbersAsDigitsProps> = ({
  descriptionMode = "inline",
  grouped = true,
}) => {
  const { t } = useTranslation();
  const { getSetting, updateSetting, isUpdating } = useSettings();
  const enabled = getSetting("write_numbers_as_digits") ?? true;

  return (
    <ToggleSwitch
      checked={enabled}
      onChange={(next) => updateSetting("write_numbers_as_digits", next)}
      isUpdating={isUpdating("write_numbers_as_digits")}
      label={t("settings.dictatedText.writeNumbers.label")}
      description={t("settings.dictatedText.writeNumbers.description")}
      descriptionMode={descriptionMode}
      grouped={grouped}
    />
  );
};
