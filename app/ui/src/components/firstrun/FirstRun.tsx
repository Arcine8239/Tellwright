import { useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Check } from "lucide-react";
import { commands } from "@/bindings";
import { useSettings } from "@/hooks/useSettings";
import { openSection } from "@/app/sectionNav";
import { useNoticeStore } from "@/stores/noticeStore";
import {
  STEPS,
  nextStep,
  prevStep,
  stepIndex,
  useFirstRun,
  type FirstRunStep,
  type IdleChoice,
} from "./firstrunStore";
import { callOptional } from "./optionalCommands";
import {
  AgentStep,
  DoneStep,
  HeyStep,
  KeybindStep,
  MicrophoneStep,
  ModelsStep,
  WelcomeStep,
  WorkModeStep,
  type StepProps,
} from "./screens";
import "./firstrun.css";
import BrandMark from "../icons/BrandMark";
import { DownloadLine } from "@/components/settings/ai/DownloadLine";

/**
 * The idle choice goes to the core (work_mode_idle_set). Work mode itself stays off: models never
 * preload, and All set's "Turn on work mode and try it" is the only thing that turns it on
 * (planner #23).
 */
export async function saveWorkModeChoices(
  idle: IdleChoice,
  source?: Record<string, unknown>,
): Promise<{ idleSaved: boolean }> {
  // work_mode_idle_set takes the choice as the core stores it: "15", "30", "60" or "never".
  const idleSaved = !!(await callOptional("workModeIdleSet", [idle], source))?.ok;
  return { idleSaved };
}

interface FirstRunProps {
  /** Called once setup is saved, to show the app. */
  onComplete: () => void;
}

/** Whisper's first run: eight steps, one job each. Progress persists, so a relaunch resumes. */
export function FirstRun({ onComplete }: FirstRunProps) {
  const { t } = useTranslation();
  const { updateSetting } = useSettings();
  const state = useFirstRun();
  const [saving, setSaving] = useState(false);
  const [saveFailed, setSaveFailed] = useState(false);

  const next = () => {
    const to = nextStep(state.step);
    if (to) state.go(to);
  };
  const back = () => {
    const to = prevStep(state.step);
    if (to) state.go(to);
  };

  // Nothing is saved until first run is marked complete: a failed completion leaves autostart and
  // the idle choice untouched, so retrying applies them once (t9-vf-23b).
  const finish = async () => {
    setSaving(true);
    setSaveFailed(false);
    const res = await commands.completeOnboarding().catch(() => null);
    if (res?.status !== "ok") {
      setSaving(false);
      setSaveFailed(true);
      return;
    }
    // vc-auto-L3: a portable copy has no login entry (d175), so it never saves start with Windows on.
    const portable = await callOptional("isPortable");
    const atLogin = portable?.ok && portable.data === true ? false : state.atLogin;
    await updateSetting("autostart_enabled", atLogin).catch(console.error);
    const { idleSaved } = await saveWorkModeChoices(state.idle);
    // vc-hunt-L6: first run is over, so a choice the core didn't take is said, with where to set it.
    if (!idleSaved) {
      useNoticeStore.getState().notify({
        key: "firstrun-idle-not-saved",
        level: "warning",
        title: t("firstrun.idleNotSaved.title"),
        detail: t("firstrun.idleNotSaved.detail"),
        action: { label: t("firstrun.idleNotSaved.open"), onClick: () => openSection("dictation", "models") },
      });
    }
    state.clear();
    onComplete();
  };

  const props: StepProps = { next, back };
  let screen: ReactNode;
  switch (state.step) {
    case "welcome":
      screen = <WelcomeStep {...props} />;
      break;
    case "microphone":
      screen = <MicrophoneStep {...props} />;
      break;
    case "keybind":
      screen = <KeybindStep {...props} />;
      break;
    case "hey":
      screen = <HeyStep {...props} />;
      break;
    case "workMode":
      screen = <WorkModeStep {...props} />;
      break;
    case "models":
      screen = <ModelsStep {...props} />;
      break;
    case "agent":
      screen = <AgentStep {...props} />;
      break;
    case "done":
      screen = (
        <DoneStep {...props} onFinish={finish} saving={saving} saveFailed={saveFailed} />
      );
      break;
  }

  return (
    <div className="fr" data-w-root="">
      <nav className="fr-path" aria-label={t("firstrun.rail.label")}>
        <div className="fr-brand">
          <BrandMark />
          {t("firstrun.rail.brand")}
        </div>
        <ol className="fr-steps">
          {STEPS.map((s) => (
            <RailStep
              key={s}
              step={s}
              current={state.step}
              reached={state.reached}
              agentSkipped={state.agentSkipped}
              onGo={() => state.go(s)}
            />
          ))}
        </ol>
        {/* The download goes on while the other steps are done. */}
        <DownloadLine onOpen={() => state.go("models")} />
        <p className="fr-path-foot">{t("firstrun.rail.later")}</p>
      </nav>
      <main className="fr-stage" key={state.step}>
        {screen}
      </main>
    </div>
  );
}

function RailStep({
  step,
  current,
  reached,
  agentSkipped,
  onGo,
}: {
  step: FirstRunStep;
  current: FirstRunStep;
  reached: FirstRunStep;
  agentSkipped: boolean;
  onGo: () => void;
}) {
  const { t } = useTranslation();
  const isCurrent = step === current;
  // Every step up to the furthest reached one is done (and can be revisited).
  const done = !isCurrent && stepIndex(step) <= stepIndex(reached);
  const label = t(`firstrun.steps.${step}`);
  const tag =
    step === "agent"
      ? agentSkipped && done
        ? t("firstrun.rail.skipped")
        : t("firstrun.rail.optional")
      : null;
  const inner = (
    <>
      <span className="fr-knot" aria-hidden="true">
        {done && <Check size={12} strokeWidth={3} />}
      </span>
      {label}
      {tag && <span className="fr-opt">{tag}</span>}
    </>
  );
  return (
    <li
      className="fr-step"
      data-state={done ? "done" : undefined}
      aria-current={isCurrent ? "step" : undefined}
    >
      {done ? (
        <button type="button" onClick={onGo}>
          {inner}
        </button>
      ) : (
        inner
      )}
    </li>
  );
}
