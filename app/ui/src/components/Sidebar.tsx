import React, { useCallback, useEffect, useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import { useTranslation } from "react-i18next";
import {
  Bot,
  FlaskConical,
  Info,
  LayoutDashboard,
  Mic,
  Settings,
  SlidersHorizontal,
  Sparkles,
  Users,
} from "lucide-react";
import { isSettingsPage } from "./shell/settingsIndex";
import { WorkModeFoot, workModeWords } from "./shell/WorkModeFoot";
import { useWorkState } from "./shell/useWorkState";
import { Mark, Ring, Tile, type Area } from "@/design/primitives";
import { still } from "@/design/motion";
import { OTHER_DIALOG } from "./shell/otherDialog";
import { AiModelsSettings } from "./settings/ai/AiModels";
import { SidebarVersion } from "./shell/SidebarVersion";
import { badgeWords, useAgentBadgeParts } from "../agent/badge";
import { useSettings } from "../hooks/useSettings";
import {
  GeneralSettings,
  AboutSettings,
} from "./settings";
import { DictationRoute } from "../app/routes/dictation";
import { MeetingsRoute } from "../app/routes/meetings";
import { AgentRoute } from "../app/routes/agent";
import { DashboardRoute } from "../app/routes/dashboard";

export type SidebarSection = keyof typeof SECTIONS_CONFIG;

interface IconProps {
  width?: number | string;
  height?: number | string;
  size?: number | string;
  className?: string;
  [key: string]: any;
}

interface SectionConfig {
  labelKey: string;
  icon: React.ComponentType<IconProps>;
  /** `null` when App renders the section itself (Debug, with its handlers). */
  component: React.ComponentType | null;
  enabled: (settings: any) => boolean;
}

export const SECTIONS_CONFIG = {
  general: {
    labelKey: "sidebar.general",
    icon: SlidersHorizontal,
    component: GeneralSettings,
    enabled: () => true,
  },
  aimodels: {
    labelKey: "aiModels.nav",
    icon: Sparkles,
    component: AiModelsSettings,
    enabled: () => true,
  },
  debug: {
    labelKey: "sidebar.debug",
    icon: FlaskConical,
    component: null,
    enabled: (settings) => settings?.debug_mode ?? false,
  },
  // Whisper feature tabs, registered once; each card fills its route file.
  dictation: {
    labelKey: "sidebar.dictation",
    icon: Mic,
    component: DictationRoute,
    enabled: () => true,
  },
  meetings: {
    labelKey: "sidebar.meetings",
    icon: Users,
    component: MeetingsRoute,
    enabled: () => true,
  },
  agent: {
    labelKey: "sidebar.agent",
    icon: Bot,
    component: AgentRoute,
    enabled: () => true,
  },
  // Settings' own page (SettingsHome, rendered by App): every settings page is reached from it.
  settings: {
    labelKey: "sidebar.settingsLabel",
    icon: Settings,
    component: null,
    enabled: () => true,
  },
  dashboard: {
    labelKey: "sidebar.dashboard",
    icon: LayoutDashboard,
    component: DashboardRoute,
    enabled: () => true,
  },
  about: {
    labelKey: "sidebar.about",
    icon: Info,
    component: AboutSettings,
    enabled: () => true,
  },
} as const satisfies Record<string, SectionConfig>;

/** The app's own tabs; every other section is a settings page, behind the one Settings entry. */
const APP_SECTIONS: SidebarSection[] = ["dashboard", "meetings", "dictation", "agent"];

/** Which colour a section's page wears; every settings page is Settings'. */
export const areaOf = (section: SidebarSection): Area =>
  section === "dashboard" ? "home" : section === "meetings" || section === "dictation" || section === "agent" ? section : "settings";

const MENU_ID = "shell-menu";

interface SidebarProps {
  activeSection: SidebarSection;
  onSectionChange: (section: SidebarSection) => void;
}

export const Sidebar: React.FC<SidebarProps> = ({
  activeSection,
  onSectionChange,
}) => {
  const { t } = useTranslation();
  const { settings } = useSettings();
  const work = useWorkState();

  const appTabs = APP_SECTIONS.filter((id) => SECTIONS_CONFIG[id].enabled(settings));
  const inSettings = activeSection === "settings" || isSettingsPage(activeSection);

  // t6-31: the Agent item carries the core's own badge (State.badge, VC L6), shown as is; Q5: its
  // tooltip and spoken name say what it counts.
  const { count: agentBadge, parts: agentParts } = useAgentBadgeParts();
  const agentWords = badgeWords(t, agentBadge, agentParts);
  const badgeText = agentBadge > 99 ? "99+" : agentBadge;

  // The menu: closed it is a pill naming the page; open, the pill has grown into the list.
  const [open, setOpen] = useState(false);
  // Flips on each pick, so the drop of glass stretches again.
  const [swing, setSwing] = useState<"a" | "b">();
  const box = useRef<HTMLDivElement>(null);
  const top = useRef<HTMLDivElement>(null);
  const pill = useRef<HTMLButtonElement>(null);
  const fold = useRef<number | undefined>(undefined);
  const close = useCallback((back: boolean) => {
    window.clearTimeout(fold.current);
    setOpen(false);
    if (back) pill.current?.focus();
  }, []);
  useEffect(() => () => window.clearTimeout(fold.current), []);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.key.toLowerCase() !== "b" || !(e.ctrlKey || e.metaKey) || e.altKey || e.shiftKey)
        return;
      // Never over a dialog (the command bar, a card asking for a yes), as Ctrl+K.
      if (document.querySelector(OTHER_DIALOG)) return;
      e.preventDefault();
      if (open) close(true);
      else setOpen(true);
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [open, close]);

  // Focus moves in as it opens. Without a scroll: the box is still a pill here, so the list would
  // scroll to show the item and slide back as the box grows, and a press on a sliding item is lost.
  useLayoutEffect(() => {
    if (!open) return;
    const nav = box.current?.querySelector("nav");
    (nav?.querySelector<HTMLElement>('[aria-current="page"]') ?? nav?.querySelector("button"))?.focus({ preventScroll: true });
  }, [open]);

  const [scrolled, setScrolled] = useState(false);
  // The closed box is as wide as what the pill says (CSS cannot ease to "auto").
  useLayoutEffect(() => {
    const width = top.current?.offsetWidth;
    if (width && !scrolled) box.current?.style.setProperty("--mw", `${width + 2}px`);
  });

  // Once the page under the pill is scrolled, the pill is its tile alone (shell.css).
  useEffect(() => {
    setScrolled(false);
    const onScroll = (e: Event) => {
      const page = e.target;
      if (!(page instanceof HTMLElement) || box.current?.contains(page)) return;
      // Only a scroller that runs under the pill.
      const at = page.getBoundingClientRect();
      if (at.top < 72 && at.left < 186) setScrolled(page.scrollTop > 8);
    };
    document.addEventListener("scroll", onScroll, true);
    return () => document.removeEventListener("scroll", onScroll, true);
  }, [activeSection]);

  const keys = (e: React.KeyboardEvent) => {
    if (!open) return;
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      close(true);
      return;
    }
    if (e.key !== "Tab") return;
    // Tab goes round inside the open menu; the page behind it waits.
    const all = [...(box.current?.querySelectorAll<HTMLButtonElement>("button:not(:disabled)") ?? [])];
    const edge = e.shiftKey ? all[0] : all[all.length - 1];
    if (document.activeElement !== edge) return;
    e.preventDefault();
    (e.shiftKey ? all[all.length - 1] : all[0])?.focus();
  };

  // The page changes at once; the menu folds a moment later, so the glass is seen to arrive.
  const pick = (go: () => void) => {
    go();
    if (!open) return;
    setSwing((s) => (s === "a" ? "b" : "a"));
    window.clearTimeout(fold.current);
    if (still()) close(true);
    else fold.current = window.setTimeout(() => close(true), 220);
  };

  const item = (
    key: string,
    at: number,
    labelKey: string,
    Icon: React.ComponentType<IconProps>,
    isActive: boolean,
    go: () => void,
    badge = 0,
  ) => (
    <button
      key={key}
      type="button"
      aria-current={isActive ? "page" : undefined}
      aria-label={badge > 0 ? t("sidebar.agentBadgeWords", { label: t(labelKey), words: agentWords }) : undefined}
      // sidebar-item: a hook for the current page's look (shell.css) and its forced-colours mark (App.css, vc-hunt-M25).
      className="sidebar-item"
      style={{ "--i": at } as CSSProperties}
      onClick={() => pick(go)}
    >
      <Tile area={key === "dashboard" ? "home" : (key as Area)}>
        <Icon width={17} height={17} strokeWidth={2} aria-hidden="true" />
      </Tile>
      <span className="truncate" title={t(labelKey)}>
        {t(labelKey)}
      </span>
      {badge > 0 && (
        <span
          className="shell-count"
          aria-hidden="true"
          // Design pass 7 (CoS ruling): the badge is everything that needs you (the core's count:
          // asks, $2 pauses and unseen results), so it says "things", apart from the Jobs count.
          // Q5: and says which ("3 waiting: 1 approval, 2 finished jobs you haven't opened").
          title={agentWords}
        >
          {badgeText}
        </span>
      )}
    </button>
  );

  const current = inSettings ? appTabs.length : appTabs.indexOf(activeSection);
  const pageName = inSettings ? t("sidebar.settingsLabel") : t(SECTIONS_CONFIG[activeSection].labelKey);
  const workWords = workModeWords(t, work);
  const workTitle = workWords ? t("sidebar.workState", { label: t("sidebar.workMode"), state: workWords }) : undefined;
  // The count is the agent's. Beside another page's name it read as that page's ("Meetings 3"), so
  // there it is a button of its own, under the nib; the Agent page and Home keep it on the pill.
  const countApart = agentBadge > 0 && activeSection !== "agent" && activeSection !== "dashboard";
  const pillName = [t("sidebar.menuName", { page: pageName }), agentBadge > 0 && !countApart ? agentWords : "", workTitle]
    .filter(Boolean)
    .join(". ");

  return (
    <>
      <div
        ref={box}
        className="shell-menu"
        data-open={open}
        data-compact={scrolled || undefined}
        onKeyDown={keys}
        // Focus going elsewhere (Ctrl+K) folds it. A press on its own bare glass keeps the focus.
        onBlur={(e) => {
          if (open && e.relatedTarget && !e.currentTarget.contains(e.relatedTarget)) close(false);
        }}
        onMouseDown={(e) => {
          if (!(e.target as Element).closest("button")) e.preventDefault();
        }}
      >
        {/* The bend in the glass (shell.css). */}
        <svg className="shell-menu__defs" width="0" height="0" aria-hidden="true">
          <filter id="w-lens" x="0" y="0" width="100%" height="100%">
            <feTurbulence type="fractalNoise" baseFrequency=".008 .012" numOctaves="1" seed="7" result="n" />
            <feGaussianBlur in="n" stdDeviation="3" result="m" />
            <feDisplacementMap in="SourceGraphic" in2="m" scale="34" xChannelSelector="R" yChannelSelector="G" />
          </filter>
        </svg>
        <div ref={top} className="shell-menu__top">
        <button
          ref={pill}
          type="button"
          className="shell-menu__pill"
          aria-expanded={open}
          aria-controls={MENU_ID}
          aria-label={pillName}
          title={workTitle}
          onClick={() => (open ? close(true) : setOpen(true))}
        >
          <Mark size={28} tile />
          <span>{pageName}</span>
          {/* Off shows nothing; on says so beside the dot. */}
          {(work.failed || (work.state && work.state !== "Off")) && (
            <span className="shell-menu__work" data-state={work.failed ? "failed" : work.state} aria-hidden="true" />
          )}
          {work.state === "On" && !work.failed && (
            <span className="shell-menu__mode">{t("sidebar.workMode")}</span>
          )}
          {agentBadge > 0 && !countApart && (
            <span className="shell-count" aria-hidden="true">
              {badgeText}
              <Ring />
            </span>
          )}
        </button>
        {countApart && (
          <button
            type="button"
            className="shell-menu__jobs"
            aria-label={t("sidebar.agentJobsNeedYou", { count: agentBadge })}
            title={agentWords}
            onClick={() => {
              // This button goes with the page it leaves; the focus waits on the pill.
              pill.current?.focus();
              pick(() => onSectionChange("agent"));
            }}
          >
            <Mark size={16} />
            <span className="shell-count" aria-hidden="true">
              {badgeText}
            </span>
          </button>
        )}
        </div>
        <nav
          id={MENU_ID}
          aria-label={t("sidebar.label")}
          className="shell-side"
          // Closed, nothing in it can be reached.
          {...(open ? {} : { inert: "" })}
        >
          <div className="shell-side__items" style={{ "--at": current } as CSSProperties}>
            {current >= 0 && <span className="shell-side__glide" data-swing={swing} aria-hidden="true" />}
            {appTabs.map((id, at) =>
              item(
                id,
                at,
                SECTIONS_CONFIG[id].labelKey,
                SECTIONS_CONFIG[id].icon,
                activeSection === id,
                () => onSectionChange(id),
                id === "agent" ? agentBadge : 0,
              ),
            )}
            {item("settings", appTabs.length, "sidebar.settingsLabel", Settings, inSettings, () => onSectionChange("settings"))}
          </div>
          <WorkModeFoot {...work} />
          <SidebarVersion />
        </nav>
      </div>
      {open && <div className="shell-veil" aria-hidden="true" onClick={() => close(true)} />}
    </>
  );
};
