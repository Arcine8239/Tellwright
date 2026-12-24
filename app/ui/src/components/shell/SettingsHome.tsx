// Settings' own page: every settings page as a row, with a search box that finds a setting by name.
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { SECTIONS_CONFIG, type SidebarSection } from "@/components/Sidebar";
import { useSettings } from "@/hooks/useSettings";
import { Group, Page, Row, Tile, type TileArea } from "@/design/primitives";
import { focusPageTitle } from "./focusPageTitle";
import { FORMER_NAMES, SETTINGS_PAGES, SETTING_NAMES, type SettingsPage } from "./settingsIndex";
import "./shell.css";

/** Which tile a page wears: identity only. */
const TILES: Record<SettingsPage, TileArea> = {
  general: "pink",
  aimodels: "agent",
  debug: "home",
  about: "teal",
};

export function SettingsHome({ onOpen }: { onOpen: (section: SidebarSection) => void }) {
  const { t } = useTranslation();
  const { settings } = useSettings();
  const [query, setQuery] = useState("");
  const q = query.trim().toLocaleLowerCase();
  const matches = (text: string) => text.toLocaleLowerCase().includes(q);

  // Under each title: what it holds, or while searching, what matched.
  const pages = SETTINGS_PAGES.filter((id) => SECTIONS_CONFIG[id].enabled(settings)).flatMap((id) => {
    const label = t(SECTIONS_CONFIG[id].labelKey);
    const names = SETTING_NAMES[id].map((key) => t(key));
    const found = q ? names.filter(matches) : names;
    const former = FORMER_NAMES[id];
    const named = matches(label) || (former !== undefined && matches(t(former)));
    return !q || found.length || named ? [{ id, label, under: found.slice(0, 3) }] : [];
  });

  const open = (id: SettingsPage) => {
    onOpen(id);
    window.setTimeout(focusPageTitle, 0);
  };

  return (
    <Page title={t("sidebar.settingsLabel")} className="shell-settings-home">
      <input
        type="search"
        className="w-input"
        value={query}
        onChange={(e) => setQuery(e.target.value)}
        placeholder={t("sidebar.searchSettings")}
        aria-label={t("sidebar.searchSettings")}
      />
      {pages.length > 0 && (
        <nav aria-label={t("sidebar.settingsLabel")}>
          <Group>
            {pages.map((p) => {
              const Icon = SECTIONS_CONFIG[p.id].icon;
              return (
                <Row
                  key={p.id}
                  tile={
                    <Tile area={TILES[p.id]}>
                      <Icon width={17} height={17} strokeWidth={2} />
                    </Tile>
                  }
                  title={p.label}
                  sub={p.under.join(", ") || undefined}
                  onClick={() => open(p.id)}
                />
              );
            })}
          </Group>
        </nav>
      )}
      {pages.length === 0 && (
        <p className="shell-settings__none" role="status">
          {t("sidebar.noSettingsFound")}
        </p>
      )}
    </Page>
  );
}
