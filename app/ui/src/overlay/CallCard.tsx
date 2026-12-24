// The call card and its start notice (d264 zoom-5, CL's design section 1). It never takes focus on its
// own, has no default button, and Enter is not bound to it: in a call Enter is a chat message.
import { meetingSends, useRunning } from "./runsOn";
import { useCallback, useEffect, useRef, type Dispatch } from "react";
import { useTranslation } from "react-i18next";
import { AppWindow, Video } from "lucide-react";
import { Button, Spinner } from "@/design/primitives";
import {
  CALL_ASK_MS,
  CALL_RESUME_MS,
  FAILED_MS,
  START_NOTICE_MS,
  STARTING_MAX_MS,
  UNDO_MS,
  callCommand,
  cardClosed,
  isolate,
  openMeetings,
  stopMeeting,
  useCountdown,
  type CallCommand,
  type CallFailKind,
} from "./callPrompt";
import type { OverlayAction, OverlayState } from "./reducer";

export interface CallActions {
  record: () => void;
  notNow: () => void;
  always: () => void;
  undo: () => void;
  stop: () => void;
  dismiss: () => void;
  openMeetings: () => void;
  /** Esc: "Not now" on the question, a plain dismiss on the notice and the failure. */
  escape: () => void;
}

/** The card's answers: each runs its core command, then says what came of it to the reducer. */
export function useCallActions(state: OverlayState, dispatch: Dispatch<OverlayAction>): CallActions {
  const latest = useRef(state);
  latest.current = state;
  const ends = useCallback(
    async (which: CallCommand | "dismiss") => {
      // dismiss is the card's own end (its timer, Esc on a notice, Dismiss): nothing for the core to do.
      const failed = which === "dismiss" ? null : await callCommand(which, latest.current.callAppId);
      // Not now that did not reach the core records nothing either way: the card goes. An Undo that failed left
      // the recording ON, so the card says so (never silent).
      if (failed && which === "undo") return dispatch({ type: "CallActionFailed", kind: "undo", reason: failed });
      dispatch({ type: "CallDismiss" });
      void cardClosed();
    },
    [dispatch],
  );
  // Record and Always start the meeting: the core says CallStarted, and so does this if it stays quiet.
  const starts = useCallback(
    async (which: "record" | "always") => {
      dispatch({ type: "CallStarting" });
      const failed = await callCommand(which, latest.current.callAppId);
      const { callApp, callAppId } = latest.current;
      if (failed) dispatch({ type: "CallFailed", reason: failed });
      else if (callApp && callAppId) dispatch({ type: "CallStarted", app: { id: callAppId, display: callApp }, auto: which === "always" });
    },
    [dispatch],
  );
  return {
    record: () => void starts("record"),
    always: () => void starts("always"),
    notNow: () => void ends("notNow"),
    undo: () => void ends("undo"),
    dismiss: () => void ends("dismiss"),
    stop: () =>
      void stopMeeting().then((failed) => {
        if (failed) return dispatch({ type: "CallActionFailed", kind: "stop", reason: failed });
        dispatch({ type: "CallDismiss" });
        void cardClosed();
      }),
    openMeetings: () => void openMeetings().finally(() => void ends("dismiss")),
    escape: () => {
      const s = latest.current;
      if (s.view !== "callPrompt") return;
      if (s.callPhase === "ask") void ends("notNow");
      else if (s.callPhase !== "starting") void ends("dismiss");
    },
  };
}

type Label = (key: string) => string;

/** The sentences for what of this meeting leaves the PC ([] when it all stays, or isn't known). */
function useSends(): string[] {
  const { t } = useTranslation();
  return meetingSends(useRunning(true)).map(([key, name]) => t(`overlay.callPrompt.${key}`, { name: isolate(name) }));
}

export function CallCard({ state, act, dispatch }: { state: OverlayState; act: CallActions; dispatch: Dispatch<OverlayAction> }) {
  const { t } = useTranslation();
  const phase = state.callPhase;
  // The app's fixed name from the core, isolated so it reads as one run in any direction (RTL).
  const app = isolate(state.callApp ?? "");
  const label: Label = (key) => t(`overlay.callPrompt.${key}`, { app });

  // "Starting…" never waits longer than STARTING_MAX_MS: the card then says so (CL 1.2).
  useEffect(() => {
    if (phase !== "starting") return;
    const id = setTimeout(() => dispatch({ type: "CallFailed", reason: t("overlay.callPrompt.failedSlow") }), STARTING_MAX_MS);
    return () => clearTimeout(id);
  }, [phase, dispatch, t]);

  if (phase === "starting") return <StartingBody label={label} />;
  if (phase === "started") return <StartedBody auto={state.callAuto} act={act} label={label} />;
  if (phase === "failed") return <FailedBody reason={state.callFailure ?? ""} kind={state.callFailKind} act={act} label={label} />;
  return <AskBody key={state.callShown} act={act} label={label} held={state.callAlwaysHeld} />;
}

function Hairline({ ms, epoch, half }: { ms: number; epoch: number; half: boolean }) {
  // Decoration only: the countdown is not announced. Reduced motion shows no movement (CSS): half at the middle.
  return <span key={epoch} className="wo-call-hairline" role="presentation" data-half={half || undefined} style={{ animationDuration: `${ms}ms` }} />;
}

function AskBody({ act, label, held }: { act: CallActions; label: Label; held: boolean }) {
  const c = useCountdown(CALL_ASK_MS, CALL_RESUME_MS, act.notNow);
  const sends = useSends();
  return (
    <div className="w-glass w-glass--strong wo-card wo-call" role="group" aria-labelledby="wo-call-title" data-interactive data-testid="overlay-call-prompt" {...c.hold}>
      <p className="wo-head wo-call-head">
        <span className="wo-call-icon" aria-hidden="true">
          <Video size={16} />
        </span>
        <span id="wo-call-title">{label("title")}</span>
      </p>
      <p className="wo-text wo-call-body">{label("body")}</p>
      {sends.map((s) => (
        <p key={s} className="wo-text wo-call-body">
          {s}
        </p>
      ))}
      {/* Set to Always, but the core asks (the session is locked or away): say why, and offer no Always. */}
      {held && <p className="wo-text wo-call-body">{label("alwaysHeld")}</p>}
      {/* Said once when the card shows; it is the way to answer without the mouse (the card takes no focus). */}
      <p className="wo-sr-only" role="status">
        {[label("announce"), ...sends].join(" ")}
      </p>
      <div className="wo-call-actions">
        {held ? (
          <span />
        ) : (
          <Button variant="ghost" size="sm" data-interactive data-testid="call-always" onClick={act.always}>
            {label("always")}
          </Button>
        )}
        <span className="wo-call-pair">
          <Button variant="secondary" size="sm" data-interactive data-testid="call-not-now" onClick={act.notNow}>
            {label("notNow")}
          </Button>
          <Button variant="primary" size="sm" data-interactive data-testid="call-record" onClick={act.record}>
            {label("record")}
          </Button>
        </span>
      </div>
      <Hairline ms={c.durationMs} epoch={c.epoch} half={c.half} />
    </div>
  );
}

function StartingBody({ label }: { label: Label }) {
  return (
    <div className="w-glass w-glass--strong wo-card wo-call" role="status" data-interactive data-testid="overlay-call-starting">
      <p className="wo-head wo-call-head">
        <Spinner label={label("starting")} />
        <span>{label("starting")}</span>
      </p>
      <span className="wo-sr-only">{label("startingAnnounce")}</span>
    </div>
  );
}

function StartedBody({ auto, act, label }: { auto: boolean; act: CallActions; label: Label }) {
  // After Record: 6 s. After an automatic start: 10 s, with Undo for all of it (CL 1.3, 1.4).
  const c = useCountdown(auto ? UNDO_MS : START_NOTICE_MS, CALL_RESUME_MS, act.dismiss);
  const sends = useSends();
  return (
    <div className="w-glass w-glass--strong wo-card wo-call wo-call-notice" role="status" data-interactive data-testid="overlay-call-started" {...c.hold}>
      <p className="wo-head wo-call-head">
        <span className="wo-call-dot" aria-hidden="true" />
        <span>{label("recording")}</span>
      </p>
      {auto && <p className="wo-text wo-call-body">{label("alwaysOn")}</p>}
      {sends.map((s) => (
        <p key={s} className="wo-text wo-call-body">
          {s}
        </p>
      ))}
      <div className="wo-call-actions">
        {auto && (
          <Button variant="secondary" size="sm" data-interactive data-testid="call-undo" aria-description={label("undoDescription")} onClick={act.undo}>
            {label("undo")}
          </Button>
        )}
        <Button variant="secondary" size="sm" data-interactive data-testid="call-stop" onClick={act.stop}>
          {label("stop")}
        </Button>
      </div>
      {auto && <Hairline ms={c.durationMs} epoch={c.epoch} half={c.half} />}
    </div>
  );
}

function FailedBody({ reason, kind, act, label }: { reason: string; kind: CallFailKind; act: CallActions; label: Label }) {
  // A start that failed stays until it is dismissed, or 30 s (CL 1.2). An Undo or Stop that failed left the
  // recording ON: that card stays until it works or the user closes it (Esc), it never times out.
  const dismiss = useRef(act.dismiss);
  dismiss.current = act.dismiss;
  useEffect(() => {
    if (kind !== "start") return;
    const id = setTimeout(() => dismiss.current(), FAILED_MS);
    return () => clearTimeout(id);
  }, [kind]);
  return (
    <div className="w-glass w-glass--strong wo-card wo-call" role="alert" data-interactive data-testid="overlay-call-failed">
      <p className="wo-head wo-call-head">
        <span className="wo-call-icon" aria-hidden="true">
          <AppWindow size={16} />
        </span>
        <span>{label(kind === "undo" ? "failedUndoTitle" : kind === "stop" ? "failedStopTitle" : "failedTitle")}</span>
      </p>
      <p className="wo-text wo-call-body">{reason}</p>
      <div className="wo-call-actions">
        {kind === "start" ? (
          <Button variant="secondary" size="sm" data-interactive data-testid="call-dismiss" onClick={act.dismiss}>
            {label("dismiss")}
          </Button>
        ) : (
          // The recording is still on: Stop is the way out, and it stays until it works.
          <Button variant="secondary" size="sm" data-interactive data-testid="call-stop" onClick={act.stop}>
            {label("stop")}
          </Button>
        )}
        <Button variant="primary" size="sm" data-interactive data-testid="call-open-meetings" onClick={act.openMeetings}>
          {label("openMeetings")}
        </Button>
      </div>
    </div>
  );
}
