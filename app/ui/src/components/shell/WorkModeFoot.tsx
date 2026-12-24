// Work mode's card at the foot of the menu: its state in words, with a dot when on and the line
// moving while it loads. It is also the switch. The core's event moves it, so it never claims a state work mode is not in.
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { invoke } from "@tauri-apps/api/core";
import { openSection } from "@/app/sectionNav";
import { Line } from "@/design/line/Line";
import type { useWorkState, WorkState } from "./useWorkState";
import "./shell.css";

const WORDS: Record<WorkState, string> = { Off: "sidebar.workOff", Loading: "sidebar.workStarting", On: "sidebar.workOn" };

type Work = ReturnType<typeof useWorkState>;

/** The state as the card and the closed menu say it; nothing while it is unknown. */
export const workModeWords = (t: TFunction, { state, failed }: Work): string =>
  failed ? t("sidebar.workFailed") : state ? t(WORDS[state]) : "";

export function WorkModeFoot({ state, failed }: Work) {
  const { t } = useTranslation();
  // Unknown, or the core refused: the settings page says why and has the same switch.
  const explain = () => openSection("dictation", "models");
  const press = () =>
    state ? void invoke("work_mode_set", { on: state === "Off" }).catch(explain) : explain();
  return (
    <button
      type="button"
      role="switch"
      aria-checked={state === "On" || state === "Loading"}
      className="shell-work"
      onClick={press}
    >
      <span className="shell-work__words">
        <b>{t("sidebar.workMode")}</b>
        <span className="shell-work__state">
          {(state === "On" || failed) && (
            <span className="shell-work__dot" data-failed={failed ? true : undefined} aria-hidden="true" />
          )}
          {workModeWords(t, { state, failed })}
        </span>
      </span>
      <span className="shell-work__switch" aria-hidden="true" />
      {/* Why the last start failed, wherever it was asked from (the bar, the tray, here). */}
      {failed && (
        <span className="shell-work__why" dir="auto">
          {failed}
        </span>
      )}
      {state === "Loading" && (
        <span className="shell-work__line">
          <Line state="thinking" height={14} label="" />
        </span>
      )}
    </button>
  );
}
