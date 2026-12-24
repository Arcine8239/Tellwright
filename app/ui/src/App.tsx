import {
  useEffect,
  useLayoutEffect,
  useState,
  useRef,
  type ReactNode,
} from "react";
import { useTranslation } from "react-i18next";
import { listen } from "@tauri-apps/api/event";
import "./App.css";
import SecureInputWarning from "./components/SecureInputWarning";
import Footer from "./components/footer";
import { FirstRun } from "./components/firstrun/FirstRun";
import { useFirstRun } from "./components/firstrun/firstrunStore";
import { Button } from "@/design/primitives";
import { ReturningPermissions } from "./components/onboarding/StandaloneScreens";
import { DebugSettings } from "./components/settings";
import { ErrorBoundary, PageBoundary } from "./components/ErrorBoundary";
import { AppLoading } from "./components/states/AppStates";
import { Sidebar, SidebarSection, SECTIONS_CONFIG, areaOf } from "./components/Sidebar";
import { PageTitle, TITLED_SECTIONS } from "./components/PageTitle";
import { CommandBar } from "./components/shell/CommandBar";
import { SettingsFrame } from "./components/shell/SettingsFrame";
import { SettingsHome } from "./components/shell/SettingsHome";
import { isSettingsPage } from "./components/shell/settingsIndex";
import { WhatsNewGate } from "./components/whats-new";
import { useSettings } from "./hooks/useSettings";
import { useSettingsStore } from "./stores/settingsStore";
import { commands } from "@/bindings";
import { NoticePanel } from "@/components/notices/NoticePanel";
import { getLanguageDirection, initializeRTL } from "@/lib/utils/rtl";
import { OPEN_PANEL_EVENT, requestChat, requestJob } from "@/agent/state";
import { OPEN_MEETINGS_EVENT } from "@/overlay/callPrompt";
import { useAppSection } from "@/app/appSection";
import { DictationRoute, type OpenPage } from "@/app/routes/dictation";
import { MeetingAlerts } from "@/app/meetings/alerts";
import { returningStart } from "@/app/returningStart";
import { raiseOldHistoryNotice } from "@/app/legacyHistory";

// flow is first-run onboarding; the rest are single screens for returning users.
type OnboardingStep =
  "flow" | "permissions" | "done";

const renderSection = (
  section: SidebarSection,
  dictationOpen: OpenPage | undefined,
) => {
  // The tray can send the user to a Dictation page (t6 tray-followups).
  if (section === "dictation") {
    return <DictationRoute openPage={dictationOpen} />;
  }
  if (section === "debug") {
    return <DebugSettings />;
  }

  const ActiveComponent =
    SECTIONS_CONFIG[section]?.component || SECTIONS_CONFIG.general.component;
  return <ActiveComponent />;
};

/** A settings page gets the shell's title above it; the app's own tabs title themselves. */
const renderSettingsContent = (
  section: SidebarSection,
  ...rest: Parameters<typeof renderSection> extends [unknown, ...infer R] ? R : never
) => {
  const body = renderSection(section, ...rest);
  if (!TITLED_SECTIONS.has(section)) return body;
  return (
    <>
      <PageTitle section={section} />
      {body}
    </>
  );
};

function App() {
  const { t, i18n } = useTranslation();
  const [onboardingStep, setOnboardingStep] = useState<OnboardingStep | null>(
    null,
  );
  // The sidebar, a page's links and the tray pick the section; a tray ask waits for the app and
  // does nothing during setup (t6-vf-207).
  const { currentSection, showSection, dictationOpen, chooseSection, pageKey } =
    useAppSection(
      onboardingStep === null
        ? "loading"
        : onboardingStep === "done"
          ? "app"
          : "onboarding",
    );
  const { settings, updateSetting } = useSettings();
  const direction = getLanguageDirection(i18n.language);
  const refreshAudioDevices = useSettingsStore(
    (state) => state.refreshAudioDevices,
  );
  const refreshOutputDevices = useSettingsStore(
    (state) => state.refreshOutputDevices,
  );
  const hasCompletedPostOnboardingInit = useRef(false);
  const settingsScrollRef = useRef<HTMLDivElement>(null);
  // Reset the scroll position whenever the active section changes.
  useLayoutEffect(() => {
    settingsScrollRef.current?.scrollTo({ top: 0 });
  }, [currentSection]);

  useEffect(() => {
    checkOnboardingStatus();
  }, []);

  // The agent icon's "Open agent panel", or a job's notice ({ job }, t6-31), brings this window forward
  // on the Agent tab, and a named job opens there (requestJob: now, or once the page mounts).
  useEffect(() => {
    const unlisten = listen<{ job?: string | null; chat?: boolean; thread?: string | null } | null>(OPEN_PANEL_EVENT, (e) => {
      requestJob(e.payload?.job);
      // The quick select's "Open chat" and a recent chat: the chat page, on that chat.
      if (e.payload?.chat) requestChat(e.payload.thread ?? null);
      showSection("agent");
    });
    return () => {
      unlisten.then((f) => f()).catch(() => {});
    };
  }, [showSection]);

  // The call card's "Open Meetings" (d264 zoom-5) brings this window forward on Meetings.
  useEffect(() => {
    const unlisten = listen(OPEN_MEETINGS_EVENT, () => showSection("meetings"));
    return () => {
      unlisten.then((f) => f()).catch(() => {});
    };
  }, [showSection]);

  // Initialize RTL direction when language changes
  useEffect(() => {
    initializeRTL(i18n.language);
  }, [i18n.language]);

  // Initialize Enigo, shortcuts, and refresh audio devices when main app loads
  useEffect(() => {
    if (onboardingStep === "done" && !hasCompletedPostOnboardingInit.current) {
      hasCompletedPostOnboardingInit.current = true;
      Promise.all([
        commands.initializeEnigo(),
        commands.initializeShortcuts(),
      ]).catch((e) => {
        console.warn("Failed to initialize:", e);
      });
      refreshAudioDevices();
      refreshOutputDevices();
      // vc-hunt-M19, d173: a notice only when old dictation history is still in the data folder.
      raiseOldHistoryNotice(t).catch(() => {});
    }
  }, [onboardingStep, refreshAudioDevices, refreshOutputDevices]);

  // Handle keyboard shortcuts for debug mode toggle
  useEffect(() => {
    const handleKeyDown = (event: KeyboardEvent) => {
      // Check for Ctrl+Shift+D (Windows/Linux) or Cmd+Shift+D (macOS)
      const isDebugShortcut =
        event.shiftKey &&
        event.key.toLowerCase() === "d" &&
        (event.ctrlKey || event.metaKey);

      if (isDebugShortcut) {
        event.preventDefault();
        const currentDebugMode = settings?.debug_mode ?? false;
        updateSetting("debug_mode", !currentDebugMode);
      }
    };

    // Add event listener when component mounts
    document.addEventListener("keydown", handleKeyDown);

    // Cleanup event listener when component unmounts
    return () => {
      document.removeEventListener("keydown", handleKeyDown);
    };
  }, [settings?.debug_mode, updateSetting]);

  // Returning users land in the app.
  const finishReturningUser = () => {
    setOnboardingStep("done");
  };

  // First run's escape hatches (see the ErrorBoundary around it).
  const [firstRunAttempt, setFirstRunAttempt] = useState(0);
  const startFirstRunOver = () => {
    useFirstRun.getState().clear();
    setFirstRunAttempt((n) => n + 1);
  };
  const skipFirstRun = () => {
    void commands
      .completeOnboarding()
      .catch(() => null)
      .finally(() => {
        useFirstRun.getState().clear();
        setOnboardingStep("done");
      });
  };

  const checkOnboardingStatus = async () => {
    try {
      const settingsResult = await commands.getAppSettings();
      const hasCompletedOnboarding =
        settingsResult.status === "ok" &&
        settingsResult.data.onboarding_completed === true;

      if (hasCompletedOnboarding) {
        // Returning user: on macOS, a missing permission comes first (d161).
        if ((await returningStart()) === "permissions") {
          setOnboardingStep("permissions");
          return;
        }

        finishReturningUser();
      } else {
        // New user - start full onboarding
        setOnboardingStep("flow");
      }
    } catch (error) {
      console.error("Failed to check onboarding status:", error);
      setOnboardingStep("flow");
    }
  };

  // Still checking onboarding status
  if (onboardingStep === null) {
    return <AppLoading onRetry={() => void checkOnboardingStatus()} />;
  }

  // Select the content for the current step. NoticePanel is rendered once,
  // beside this node, so errors surface on every step, including onboarding.
  let content: ReactNode;
  if (onboardingStep === "flow") {
    // Whisper's own first run (t9 DP-SCREENS). The inherited flow is retired (t9 onboarding-tryit).
    content = (
      // A crash that repeats on one step must never trap the user (t9-vf-21): start over, or skip
      // setup and go to the app; either way there is a way forward.
      <ErrorBoundary
        key={firstRunAttempt}
        context="First run"
        fallback="panel"
        actions={
          <>
            <Button variant="secondary" onClick={startFirstRunOver}>
              {t("states.crash.startOver")}
            </Button>
            <Button variant="ghost" onClick={skipFirstRun}>
              {t("states.crash.skipSetup")}
            </Button>
          </>
        }
      >
        <FirstRun onComplete={() => setOnboardingStep("done")} />
      </ErrorBoundary>
    );
  } else if (onboardingStep === "permissions") {
    content = (
      <ReturningPermissions
        onComplete={finishReturningUser}
      />
    );
  } else {
    content = (
      <div
        dir={direction}
        data-w-root=""
        data-area={areaOf(currentSection)}
        className="h-screen flex flex-col select-none cursor-default"
      >
        <ErrorBoundary context="What's New">
          <WhatsNewGate />
        </ErrorBoundary>
        {/* Main content area that takes remaining space */}
        <div className="flex-1 flex overflow-hidden">
          <Sidebar
            activeSection={currentSection}
            onSectionChange={chooseSection}
          />
          {/* The page, the window's full width, with the scrollable content in it. */}
          <div className="shell-panel">
            <Footer />
            <div ref={settingsScrollRef} className="shell-scroll flex-1 overflow-y-auto">
              <div className="flex flex-col items-center px-[max(var(--w-page-gutter),64px)] max-[639px]:px-[var(--w-page-gutter)] pt-[var(--w-page-top)] pb-4 gap-4">
                <SecureInputWarning />
                {/* A page that crashes says so and offers Try again; switching pages, or asking
                    for the same one again (sidebar, tray), resets it. */}
                <PageBoundary section={currentSection} ask={pageKey}>
                  {currentSection === "settings" ? (
                    <div data-testid="page" className="w-page">
                      <SettingsHome onOpen={chooseSection} />
                    </div>
                  ) : isSettingsPage(currentSection) ? (
                    <SettingsFrame onBack={() => chooseSection("settings")}>
                      <div data-testid="page" className="w-page">
                        {renderSettingsContent(currentSection, dictationOpen)}
                      </div>
                    </SettingsFrame>
                  ) : (
                    <div data-testid="page" className="w-page">
                      {renderSettingsContent(currentSection, dictationOpen)}
                    </div>
                  )}
                </PageBoundary>
              </div>
            </div>
          </div>
        </div>
        <CommandBar />
      </div>
    );
  }

  return (
    <>
      {content}
      <NoticePanel />
      {/* vc-hunt-M3: a meeting's error reaches the user from any tab, not only Meetings. */}
      <MeetingAlerts />
    </>
  );
}

export default App;
