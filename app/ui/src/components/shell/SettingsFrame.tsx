// A settings page: on its own, with the way back to Settings above it.
import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { ChevronLeft } from "lucide-react";
import { Button } from "@/design/primitives";
import { focusPageTitle } from "./focusPageTitle";
import "./shell.css";

export function SettingsFrame({ onBack, children }: { onBack: () => void; children: ReactNode }) {
  const { t } = useTranslation();
  const back = () => {
    onBack();
    window.setTimeout(focusPageTitle, 0);
  };
  return (
    <div className="shell-settings">
      <Button variant="ghost" className="shell-settings__back" aria-label={t("sidebar.backToSettings")} onClick={back}>
        <ChevronLeft width={16} height={16} aria-hidden="true" />
        {t("sidebar.settingsLabel")}
      </Button>
      {children}
    </div>
  );
}
