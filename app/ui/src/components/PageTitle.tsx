import { useTranslation } from "react-i18next";
import { SECTIONS_CONFIG, type SidebarSection } from "./Sidebar";
import { PageHeading } from "./PageHeading";

/** Settings pages that the shell titles; the app's own tabs (dashboard, dictation…) draw their own headers. */
export const TITLED_SECTIONS = new Set<SidebarSection>([
  "general",
  "debug",
  // "aimodels" titles itself. "about" too: its licences sub-page has its own title (t6-19).
]);

/** A settings page's title: its sidebar label. */
export function PageTitle({ section }: { section: SidebarSection }) {
  const { t } = useTranslation();
  return <PageHeading>{t(SECTIONS_CONFIG[section].labelKey)}</PageHeading>;
}
