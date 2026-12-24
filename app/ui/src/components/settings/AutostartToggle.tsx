import React, { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { commands } from "@/bindings";
import { ToggleSwitch } from "../ui/ToggleSwitch";
import { useSettings } from "../../hooks/useSettings";

interface AutostartToggleProps {
  descriptionMode?: "inline" | "tooltip";
  grouped?: boolean;
}

export const AutostartToggle: React.FC<AutostartToggleProps> = React.memo(
  ({ descriptionMode = "tooltip", grouped = false }) => {
    const { t } = useTranslation();
    const { getSetting, updateSetting, isUpdating } = useSettings();

    // vc-hunt-L8: a portable copy never touches the login entry (it is the installed copy's), so
    // its switch shows off, can't be turned, and says why.
    const [portable, setPortable] = useState(false);
    useEffect(() => {
      let live = true;
      commands
        .isPortable()
        .then((p) => {
          if (live) setPortable(p);
        })
        .catch(console.error);
      return () => {
        live = false;
      };
    }, []);

    const autostartEnabled =
      !portable && (getSetting("autostart_enabled") ?? false);

    return (
      <ToggleSwitch
        checked={autostartEnabled}
        onChange={(enabled) => updateSetting("autostart_enabled", enabled)}
        disabled={portable}
        isUpdating={isUpdating("autostart_enabled")}
        label={t("settings.advanced.autostart.label")}
        description={t(
          portable
            ? "settings.advanced.autostart.portable"
            : "settings.advanced.autostart.description",
        )}
        descriptionMode={descriptionMode}
        grouped={grouped}
      />
    );
  },
);
