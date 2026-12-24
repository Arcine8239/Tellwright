import React from "react";
import { useTranslation } from "react-i18next";
import { Dropdown } from "../ui/Dropdown";
import { SettingContainer } from "../ui/SettingContainer";
import { ResetButton } from "../ui/ResetButton";
import { useSettings } from "../../hooks/useSettings";
import { findMic } from "@/lib/microphone";

interface MicrophoneSelectorProps {
  descriptionMode?: "inline" | "tooltip";
  grouped?: boolean;
}

/** The microphone list, as a dropdown: Settings' selector, and Try it's. */
export const MicrophoneDropdown: React.FC<{
  /** Names the dropdown; Settings' title, Microphone, by default. */
  label?: string;
  placement?: "below" | "above";
  tone?: "brand" | "neutral";
  /** After a microphone is picked and saved. */
  onPicked?: () => void;
}> = ({ label, placement, tone, onPicked }) => {
  const { t } = useTranslation();
  const {
    getSetting,
    updateSetting,
    isUpdating,
    isLoading,
    audioDevices,
    refreshAudioDevices,
  } = useSettings();

  // t6-23: options are keyed by device id, which is what's saved (dictation opens a device by id).
  // A legacy stored name still finds its device; the default entry's id is "default".
  const stored = getSetting("selected_microphone");
  const selectedMicrophone =
    findMic(stored, audioDevices)?.index ??
    (!stored || stored === "Default" ? "default" : stored);

  const handleMicrophoneSelect = async (deviceId: string) => {
    await updateSetting("selected_microphone", deviceId);
    onPicked?.();
  };

  const microphoneOptions = audioDevices.map((device) => ({
    value: device.index,
    label: device.name,
  }));

  return (
    <Dropdown
      label={label ?? t("settings.sound.microphone.title")}
      options={microphoneOptions}
      selectedValue={selectedMicrophone}
      onSelect={handleMicrophoneSelect}
      placeholder={
        isLoading || audioDevices.length === 0
          ? t("settings.sound.microphone.loading")
          : t("settings.sound.microphone.placeholder")
      }
      disabled={
        isUpdating("selected_microphone") ||
        isLoading ||
        audioDevices.length === 0
      }
      onOpen={refreshAudioDevices}
      placement={placement}
      tone={tone}
    />
  );
};

export const MicrophoneSelector: React.FC<MicrophoneSelectorProps> = React.memo(
  ({ descriptionMode = "tooltip", grouped = false }) => {
    const { t } = useTranslation();
    const { resetSetting, isUpdating, isLoading } = useSettings();

    const handleReset = async () => {
      await resetSetting("selected_microphone");
    };

    return (
      <SettingContainer
        title={t("settings.sound.microphone.title")}
        description={t("settings.sound.microphone.description")}
        descriptionMode={descriptionMode}
        grouped={grouped}
      >
        <div className="flex items-center space-x-1">
          <MicrophoneDropdown />
          <ResetButton
            ariaLabel={t("common.resetSetting", {
              setting: t("settings.sound.microphone.title"),
            })}
            onClick={handleReset}
            disabled={isUpdating("selected_microphone") || isLoading}
          />
        </div>
      </SettingContainer>
    );
  },
);
