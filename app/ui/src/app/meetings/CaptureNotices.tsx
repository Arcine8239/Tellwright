import { AppWindow } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { CaptureSource, MicGap } from "@/bindings";
import { clock } from "./model";
import { Notice } from "./Notice";

/** "app" (a call app's audio only) is not in the generated CaptureSource until zoom-0's bindings land: read by name. */
const isApp = (capture: string) => capture === "app";

/** The notices said in the past tense once the meeting is over. */
type Said =
  | "browser"
  | "app"
  | "allButWhisper"
  | "noMic"
  | "micBlocked"
  | "micSilent"
  | "noEcho"
  | "micFallback"
  | "micFallbackDefault"
  | "micBackOn";

/** What a meeting's recording really holds, said plainly (Verification B H1, M1): which browser
 *  (every tab in it is recorded), or a warning for everything but Whisper, a mic without echo
 *  cancellation, a call track that has gone silent under the user's speech, a mic lost mid-meeting
 *  (vc-hunt-H1), or a mic Windows blocks or that sends only silence (vc-hunt-M8). */
export const CaptureNotices = ({
  capture,
  app,
  echoCancelled,
  mic,
  callSilent,
  live,
  micName = null,
  micFallback = false,
  micGaps = [],
  micBlocked = false,
  micSilent = false,
  show = "all",
}: {
  capture: CaptureSource;
  app: string | null;
  echoCancelled: boolean;
  mic: boolean;
  callSilent: boolean;
  /** A live meeting whose source isn't known yet says so rather than nothing (VB M-1). */
  live: boolean;
  /** The mic recorded, when Windows named it (decision 78 (d)). */
  micName?: string | null;
  /** The mic picked in Settings wasn't connected, so `micName` (the Windows default) stood in. */
  micFallback?: boolean;
  /** When the user's mic wasn't recorded; one still open means it is lost right now (vc-hunt-H1). */
  micGaps?: MicGap[];
  /** Windows' privacy switches kept the mic closed, so only the call is recorded (vc-hunt-M8). */
  micBlocked?: boolean;
  /** The mic has sent only exact zeros: muted, or Windows feeding silence (vc-hunt-M8). */
  micSilent?: boolean;
  /** An opened meeting puts the plain "what was recorded" line at its foot and keeps the rest up top. */
  show?: "all" | "source" | "rest";
}) => {
  const { t } = useTranslation();
  const lost = micGaps.find((g) => g.back_ms === null);
  const missed = micGaps.filter((g) => g.back_ms !== null);
  const lastBack = missed.reduce<number | null>((at, g) => Math.max(at ?? 0, g.back_ms ?? 0), null);
  // VC L5: a finished meeting says what it recorded in the past tense; only the live one is
  // "recording" (another meeting may be recording while this one is read).
  const said = (key: Said) => (live ? `meetings.capture.${key}` : `meetings.capture.past.${key}`);
  const source = show !== "rest";
  const rest = show !== "source";
  return (
    <>
      {source && capture === "browser" && (
        <p className="w-hint" data-testid="capture-source">
          {t(said("browser"), { app: app ?? t("meetings.capture.theBrowser") })}
        </p>
      )}
      {source && isApp(capture) && (
        // d264 zoom-5: a call app's own audio (Zoom): the good case, said as a hint with its icon, never as a warning.
        <p className="w-hint" data-testid="capture-source">
          <AppWindow size={14} aria-hidden="true" /> {t(said("app"), { app: app ?? "" })}
        </p>
      )}
      {rest && (
        <>
      {capture === "all_but_whisper" && <Notice tone="warning">{t(said("allButWhisper"))}</Notice>}
      {capture === "none" && live && <Notice tone="warning">{t("meetings.capture.unknown")}</Notice>}
      {capture !== "none" && !mic && <Notice tone="warning">{t(said(micBlocked ? "micBlocked" : "noMic"))}</Notice>}
      {capture !== "none" && mic && !echoCancelled && <Notice tone="warning">{t(said("noEcho"))}</Notice>}
      {mic && micFallback && (
        // Decision 78 (d): one line, naming the mic recorded instead of the one picked in Settings.
        <p className="w-hint" data-testid="mic-fallback">
          {micName ? t(said("micFallback"), { name: micName }) : t(said("micFallbackDefault"))}
        </p>
      )}
      {callSilent && <Notice tone="warning">{t("meetings.capture.callSilent")}</Notice>}
      {mic && micSilent && <Notice tone="warning">{t(said("micSilent"))}</Notice>}
      {lost && (
        <Notice tone="warning">
          {t(live ? "meetings.capture.micLost" : "meetings.capture.past.micLost", { at: clock(lost.lost_ms) })}
        </Notice>
      )}
      {missed.map((g) => (
        <p key={g.lost_ms} className="w-hint" data-testid="mic-gap">
          {t("meetings.capture.micGap", { from: clock(g.lost_ms), to: clock(g.back_ms ?? g.lost_ms) })}
        </p>
      ))}
      {mic && !lost && lastBack !== null && micName && (
        // vc-mrec-M2: a reopened mic may be another device: the meeting says which one records.
        <p className="w-hint" data-testid="mic-back-on">
          {t(said("micBackOn"), { at: clock(lastBack), name: micName })}
        </p>
      )}
        </>
      )}
    </>
  );
};
