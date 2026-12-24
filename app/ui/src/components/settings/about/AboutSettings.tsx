import React, { useState, useEffect, useRef } from "react";
import { Licences } from "./Licences";
import { useTranslation } from "react-i18next";
import { openUrl } from "@tauri-apps/plugin-opener";
import { SettingsGroup } from "../../ui/SettingsGroup";
import { SettingContainer } from "../../ui/SettingContainer";
import { Button } from "@/design/primitives";
import { AppDataDirectory } from "../AppDataDirectory";
import { ShowWhatsNewOnUpdate } from "../ShowWhatsNewOnUpdate";
import { ThemeSelector } from "../ThemeSelector";
import { LogDirectory } from "../debug";
import { PageHeading } from "../../PageHeading";
import { useAppVersion } from "../../shell/SidebarVersion";

export const AboutSettings: React.FC = () => {
  const { t } = useTranslation();
  const version = useAppVersion();
  const [showLicences, setShowLicences] = useState(false);
  const viewLicences = useRef<HTMLButtonElement>(null);
  const returning = useRef(false);
  useEffect(() => {
    if (!showLicences && returning.current) viewLicences.current?.focus();
  }, [showLicences]);

  if (showLicences)
    return (
      <>
        <PageHeading>{t("settings.about.licences.title")}</PageHeading>
        <Licences
          onBack={() => {
            returning.current = true;
            setShowLicences(false);
          }}
        />
      </>
    );

  return (
    <>
      <PageHeading>{t("sidebar.about")}</PageHeading>
      <div className="w-full space-y-6">
        {/* Design pass P3: two named groups, not a second "About" under the page's own title. */}
        <SettingsGroup title={t("settings.about.groups.look")}>
          {/* Decision 179: Whisper is English only until a translation is complete, so no app language
              picker. AppLanguageSelector, the saved app_language and the locale files stay. */}
          <ThemeSelector descriptionMode="tooltip" grouped={true} />
        </SettingsGroup>
        <SettingsGroup title={t("settings.about.groups.app")}>
          <SettingContainer
            title={t("settings.about.version.title")}
            description={t("settings.about.version.description")}
            grouped={true}
          >
            <span className="text-w-small font-w-mono tabular-nums text-w-ink-soft">
              {version && `v${version}`}
            </span>
          </SettingContainer>

          <ShowWhatsNewOnUpdate descriptionMode="tooltip" grouped={true} />

          <AppDataDirectory descriptionMode="tooltip" grouped={true} />
          <LogDirectory grouped={true} />
        </SettingsGroup>

        <SettingsGroup title={t("settings.about.acknowledgments.title")}>
          <SettingContainer
            title={t("settings.about.acknowledgments.ggml.title")}
            description={t("settings.about.acknowledgments.ggml.description")}
            grouped={true}
            layout="stacked"
          >
            <div className="text-w-small text-w-ink-soft">
              {t("settings.about.acknowledgments.ggml.details")}
            </div>
          </SettingContainer>
          <SettingContainer
            title={t("settings.about.licences.title")}
            description={t("settings.about.licences.description")}
            grouped={true}
            descriptionMode="inline"
          >
            <Button
              ref={viewLicences}
              variant="secondary"
              size="sm"
              onClick={() => setShowLicences(true)}
            >
              {t("settings.about.licences.open")}
            </Button>
          </SettingContainer>
        </SettingsGroup>

        <p className="text-w-small text-w-ink-soft">
          {t("settings.about.createdBy")}
        </p>
      </div>
    </>
  );
};
