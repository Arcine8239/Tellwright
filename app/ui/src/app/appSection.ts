import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { SidebarSection } from "@/components/Sidebar";
import { requestJob } from "@/agent/state";
import { useMainSection, type MainTarget } from "./mainSection";
import type { DictationPage, OpenPage } from "./routes/dictation";
import { registerSectionOpener } from "./sectionNav";

/** Where the main window is: still finding out, in first run or the permissions screen, or in the app. */
export type AppStage = "loading" | "onboarding" | "app";

/**
 * The main window's section: the sidebar and a page's links choose it, and so does a tray item
 * (t6 tray-followups). A tray ask that arrives while first run or the permissions screen is up does
 * nothing, so setup still ends on the usual first page (t6-vf-207); one that arrives while the window
 * is still loading (a cold start the tray opened) waits for the app and is dropped if setup comes first.
 */
export const useAppSection = (stage: AppStage) => {
  const [currentSection, setCurrentSection] = useState<SidebarSection>("dictation");
  // The tray's last ask for a Dictation page. A sidebar click drops it, so going back to
  // Dictation later opens on its first page as usual.
  const [dictationOpen, setDictationOpen] = useState<OpenPage | undefined>();
  // Each ask for a section (sidebar, link, tray, agent panel) counts, so a page that crashed renders
  // again when it's asked for while shown: App gives pageKey to its PageBoundary as the ask (vb-clapp-L1).
  const [asks, setAsks] = useState(0);
  const showSection = useCallback((section: SidebarSection) => {
    setAsks((n) => n + 1);
    setCurrentSection(section);
  }, []);
  const chooseSection = useCallback(
    (section: SidebarSection) => {
      setDictationOpen(undefined);
      showSection(section);
    },
    [showSection],
  );
  // A page's link to another section (design pass 14) switches the same way the sidebar does; a
  // link to a Dictation page (d217's notice to Your words) opens that page, as the tray's do.
  const openLink = useCallback(
    (section: SidebarSection, page?: DictationPage) => {
      setDictationOpen((o) => (page ? { page, n: (o?.n ?? 0) + 1 } : undefined));
      showSection(section);
    },
    [showSection],
  );
  useEffect(() => registerSectionOpener(openLink), [openLink]);

  const openTarget = useCallback((target: MainTarget) => {
    // t6-31: a job's notice ("agent/job/<id>") opens that job on the Agent page.
    requestJob(target.job);
    const { page } = target;
    setDictationOpen((o) => (page ? { page, n: (o?.n ?? 0) + 1 } : undefined));
    showSection(target.section);
  }, [showSection]);

  const stageNow = useRef(stage);
  useLayoutEffect(() => {
    stageNow.current = stage;
  });
  const waiting = useRef<MainTarget | null>(null);
  // t6 tray-followups: a tray item ("A model didn't load", Open, Settings) picks the page.
  useMainSection(
    useCallback(
      (target: MainTarget) => {
        if (stageNow.current === "app") openTarget(target);
        else if (stageNow.current === "loading") waiting.current = target;
      },
      [openTarget],
    ),
  );
  useEffect(() => {
    if (stage === "loading") return;
    const target = waiting.current;
    waiting.current = null;
    if (target && stage === "app") openTarget(target);
  }, [stage, openTarget]);

  return {
    currentSection,
    /** Shows a section and keeps the tray's Dictation page (the agent panel's "Open agent panel"). */
    showSection,
    dictationOpen,
    chooseSection,
    pageKey: `${currentSection}:${asks}`,
  };
};
