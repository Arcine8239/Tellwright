import type { SidebarSection } from "@/components/Sidebar";
import type { DictationPage } from "./routes/dictation";

type Opener = (section: SidebarSection, page?: DictationPage) => void;

/**
 * In-app links between sections (design pass 14: Dictation's "Startup options are in General").
 * App registers how it switches sections; a page asks for one without importing App. A link can
 * name a Dictation page too (d217: a notice's link to Your words).
 */
let opener: Opener | null = null;

export const registerSectionOpener = (open: Opener) => {
  opener = open;
  return () => {
    if (opener === open) opener = null;
  };
};

export const openSection = (section: SidebarSection, page?: DictationPage) =>
  opener?.(section, page);
