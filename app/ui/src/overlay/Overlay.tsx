import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useReducer,
  useRef,
  useState,
  type CSSProperties,
  type FormEvent,
  type ReactNode,
  type RefObject,
} from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { invoke } from "@tauri-apps/api/core";
import { emit, listen } from "@tauri-apps/api/event";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { Check, Copy, OctagonX, Sparkles } from "lucide-react";
import {
  Button,
  Kbd,
  Pulse,
  StatusDot,
  TextField,
} from "@/design/primitives";
import { Line, type LineState } from "@/design/line/Line";
import { ipc } from "@/ipc";
import { useKeybinds, type Keys } from "@/hooks/useKeybinds";
import { modeName } from "@/app/dictation/logic";
import { events, overlayCommands, OVERLAY_RECTS_EVENT, type OverlayEvent } from "./events";
import { CallCard, useCallActions } from "./CallCard";
import { isolate, type CallPhase } from "./callPrompt";
import { describeError } from "./errors";
import { capMissing } from "./missing";
import { highlightBox, reachBox, toPhysical, windowMetrics, type Box } from "./geometry";
import { initialState, overlayReducer, type LearnedItem, type OverlayState } from "./reducer";
import { MIC_LEVEL_EVENT, nextLevels, optionalCommand, OVERLAY_EXIT_EVENT, WAVE_BARS } from "./upcoming";
import { elsewhere, useRunning } from "./runsOn";
import "./Overlay.css";

type Result = { status: "ok" } | { status: "error"; error: string };
type Run = (call: () => Promise<Result>) => Promise<void>;

/** The work-mode card's "Turn on": sent and waiting for the take to start, or nothing came of it. */
type WorkAsk = "asking" | "failed" | null;
const WORK_ANSWER_MS = 5000;

const IDLE_WAVE = Array.from({ length: WAVE_BARS }, () => 0);
const STACK_GAP = 12; // between the text box and the stack beside it
const STACK_WIDTH = 470;
const DROP_MS = 420;

interface Actions {
  accept: () => void;
  acceptPlain: () => void;
  cancel: () => void;
  /** vb-d192-M1: the overlay's own Esc on a plain take goes to the core (Input::Esc), which cancels
   * a short take and asks first on a long one. */
  esc: () => void;
  startComment: () => void;
  answer: (yes: boolean) => void;
  /** t6-31 (decision 71): stop every agent job and end this take without sending, through the session. */
  stopAll: () => void;
  /** FB1: a listening pill's Enter in a fallback; unset while the core's hook has Enter. */
  takeEnter?: () => void;
}

/** The dictation overlay (t6 D1-OVERLAY): one state machine driven by the core's `overlay` event. */
// The newest mic level (RMS, 0 to 1) from which someone is talking.
// shortcut: a fixed floor; a room louder than this keeps the line's keys away. Tune it on a real mic.
const VOICE_LEVEL = 0.015;
const PAUSE_MS = 2000;
const HEARD_KEY = "tellwright.lineKeysSeen";

/** The line alone shows no keys while the person talks. Enter and Esc come up after 2 s without a
 * voice, and at once until the app has heard one (its first use). */
function useLineKeys(onLine: boolean): boolean {
  const [up, setUp] = useState(false);
  useEffect(() => {
    if (!onLine) return;
    let quiet: ReturnType<typeof setTimeout> | undefined;
    const wait = () => {
      clearTimeout(quiet);
      quiet = setTimeout(() => setUp(true), PAUSE_MS);
    };
    let heard = true;
    try {
      heard = localStorage.getItem(HEARD_KEY) !== null;
    } catch {
      // No storage: wait out the pause like any later take.
    }
    if (heard) wait();
    else setUp(true);
    const off = listen(MIC_LEVEL_EVENT, (e) => {
      if ((nextLevels(IDLE_WAVE, e.payload)?.[WAVE_BARS - 1] ?? 0) < VOICE_LEVEL) return;
      try {
        localStorage.setItem(HEARD_KEY, "1");
      } catch {
        // Nothing to remember with: the next take shows the keys at once again.
      }
      setUp(false);
      wait();
    });
    return () => {
      clearTimeout(quiet);
      setUp(false);
      void off.then((f) => f());
    };
  }, [onLine]);
  return onLine && up;
}

export default function Overlay() {
  const { t } = useTranslation();
  const [state, dispatch] = useReducer(overlayReducer, initialState);
  // d264 zoom-5: the call card's answers (its own commands; never the dictation's).
  const call = useCallActions(state, dispatch);
  const [localError, setLocalError] = useState<string | null>(null);
  // Counts the events that end what commands were about: Show, Hide, Inserted.
  const commandEpoch = useRef(0);
  const [workAsk, setWorkAsk] = useState<WorkAsk>(null);
  const askRef = useRef(0);
  const rootRef = useRef<HTMLDivElement>(null);
  // Read again as the pill shows: this window hears no save. No key known: no key named.
  const keys = useKeybinds(state.visible);
  const [exiting, setExiting] = useState(false);
  // Set once the rect hook exists: forgets the last report so the next one is sent even if unchanged;
  // with `now`, sends it at once (for an event that may change nothing on the page).
  const forgetRects = useRef<(now?: boolean) => void>(() => {});
  // The Error occurrence the user closed (not its text: vf-27).
  const [dismissed, setDismissed] = useState<number | null>(null);
  // Whether the window has the keyboard, for the click prompt (t6-vf-176, 178).
  const [windowFocused, setWindowFocused] = useState(() => document.hasFocus());
  // A draft fix has the keys (start_draft_edit to end_draft_edit, t10 W5): Esc is the fix's then,
  // not the take's, so the pill drops its Esc hint (d192).
  const [editing, setEditing] = useState(false);
  // The card has dropped into the text box (a confirmed paste); it stays gone until the next piece.
  const [dropped, setDropped] = useState(false);
  const running = useRunning(state.visible);
  const wordsOff = running?.find((f) => f.feature === "live_speech")?.choice.source === "off";
  const lineKeys = useLineKeys(state.visible && capsuleShape(state, wordsOff) === "line");

  // The offer, and a draft that replaced it, count for Enter only once drawn: tell the core after two
  // frames, or by a plain timer when no frame comes (nothing here may depend on motion having run).
  const shownOffer = state.offer !== undefined && (state.view === "offer" || (state.view === "draft" && state.draftDone));
  useEffect(() => {
    if (!shownOffer) return;
    let told = false;
    const tell = () => {
      if (told) return;
      told = true;
      void overlayCommands.overlayOfferDrawn().catch(() => {});
    };
    let frame = requestAnimationFrame(() => (frame = requestAnimationFrame(tell)));
    const timer = window.setTimeout(tell, FRAME_WAIT_MS);
    return () => {
      cancelAnimationFrame(frame);
      window.clearTimeout(timer);
    };
  }, [shownOffer, state.view, state.draft]);

  useEffect(() => {
    const off = events.overlay.listen((e) => {
      setExiting(false);
      // A new session starts clean: a failed command from the last one doesn't follow it (vf-26).
      // Inserted means the text went in, so an earlier failed command is stale (latest event wins).
      const t = (e.payload as { type: string }).type;
      // Insert (d240): the core says "pasted" or "typed" only once the text is known to be in the box. A
      // failed or clipboard insert never drops; its own card says what happened and what to do.
      const via = t === "Inserted" ? (e.payload as { via?: unknown }).via : undefined;
      if (via === "pasted" || via === "typed") {
        if (dropCard(rootRef.current)) setDropped(true);
      } else if (t === "Show" || t === "WorkPrompt" || t === "AgentStart") {
        document.querySelectorAll(".wo-drop").forEach((el) => el.remove());
        setDropped(false);
      } else if (t === "Hide") setDropped(false);
      // A new prompt, a take or a close: the last "Turn on" is over.
      if (t === "WorkPrompt" || t === "Show" || t === "Hide") {
        askRef.current += 1;
        setWorkAsk(null);
      }
      if (t === "Show" || t === "Hide" || t === "Inserted") {
        setLocalError(null);
        // t6-vf-138: a command sent before this event can no longer put its error over what followed.
        commandEpoch.current += 1;
      }
      // The core clears the overlay's rects when it shows the window: send them again (vf-80).
      // A call view and the work mode prompt open it with no Show (vc-zoom5-bareshow-H1), so their own
      // events send them again too (cl-zoomui-card-rects-M1).
      if (t === "Show") forgetRects.current();
      else if (t === "WorkPrompt" || t.startsWith("Call")) forgetRects.current(true);
      // The core's foreground request can land after its own check saw a refusal, so the focus may
      // already be here, and a focused window needs no click (t6-vf-176). But hasFocus() can also be
      // stale: focus given back to the app before a failed re-arm, with the blur not yet seen
      // (t6-vf-178). So the prompt is kept, hidden while the window has focus, and the blur shows it.
      // Fallback on (t6-vf-185) asks for the same click, so it re-reads the focus the same way.
      if (e.payload.type === "NeedsClick" || (e.payload.type === "Fallback" && e.payload.on))
        setWindowFocused(document.hasFocus());
      dispatch(e.payload as OverlayEvent);
    });
    // The core holds a new page's events (the work prompt among them) until it listens (t6-21).
    void off.then(() => optionalCommand("overlayReady")?.()).catch(() => {});
    const offExit = listen(OVERLAY_EXIT_EVENT, () => setExiting(true));
    return () => {
      void off.then((f) => f());
      void offExit.then((f) => f());
    };
  }, []);

  useEffect(() => {
    if (!state.visible) setLocalError(null);
  }, [state.visible]);

  // The work-mode card is never silent: an answer that brings no change in time counts as failed.
  useEffect(() => {
    if (workAsk !== "asking") return;
    const timer = setTimeout(() => setWorkAsk("failed"), WORK_ANSWER_MS);
    return () => clearTimeout(timer);
  }, [workAsk]);

  // NeedsClick (r3-F1): the user's click gave the window focus, so the prompt has done its job.
  useEffect(() => {
    const focused = () => {
      setWindowFocused(true);
      dispatch({ type: "Focused" });
    };
    const blurred = () => setWindowFocused(false);
    window.addEventListener("focus", focused);
    window.addEventListener("blur", blurred);
    return () => {
      window.removeEventListener("focus", focused);
      window.removeEventListener("blur", blurred);
    };
  }, []);

  // Commands answer with a Result; a failure is shown in place, never thrown away.
  const run: Run = useCallback(async (call) => {
    const sentAt = commandEpoch.current;
    const answer = (error: string | null) => {
      if (commandEpoch.current === sentAt) setLocalError(error);
    };
    try {
      const r = await call();
      answer(r.status === "error" ? r.error : null);
    } catch (err) {
      answer(String(err));
    }
  }, []);

  // The draft as the user fixed it by typing (t10 W5); null while it is as the model wrote it.
  const edited = useRef<string | null>(null);
  const on: Actions = {
    accept: () => {
      const text = edited.current;
      if (text === null || text === state.draft) return void run(() => overlayCommands.acceptDraft());
      // accept_draft_edited (Dict Backend t10-3): inserts the fixed text and learns the swapped words.
      void run(() => overlayCommands.acceptDraftEdited(text));
    },
    acceptPlain: () => void run(() => overlayCommands.acceptPlain()),
    cancel: () => void run(() => overlayCommands.cancel()),
    esc: () => void run(() => overlayCommands.overlayEsc()),
    startComment: () => void run(() => overlayCommands.startComment()),
    answer: (yes) => {
      if (!yes) return void run(() => overlayCommands.answerWorkPrompt(false));
      if (workAsk === "asking") return;
      const asked = ++askRef.current;
      setWorkAsk("asking");
      const failed = (why: unknown) => {
        console.warn("work mode: the card's Turn on failed", why);
        if (askRef.current === asked) setWorkAsk("failed");
      };
      void overlayCommands.answerWorkPrompt(true).then((r) => {
        if (r.status === "error") failed(r.error);
      }, failed);
    },
    // Dict Backend's agent_overlay_stop_all: stops all, cancels the take (never sends it), handles a
    // failed stop safely and says AgentStopped. By name until the regenerated bindings carry it.
    stopAll: () =>
      void run(async () => {
        const fn = optionalCommand("agentOverlayStopAll");
        if (fn) return fn();
        await invoke("agent_overlay_stop_all");
        return { status: "ok" as const, data: null };
      }),
  };

  // Close always dismisses the card here, even if the core's cancel fails (vf-23).
  const error = (state.errorSeq !== dismissed ? state.error : null) ?? localError;
  // t6-vf-185 (Planner): with the Enter hook off for the piece, every time the window lacks the keyboard.
  const askForClick = (state.needsClick || state.fallback) && !windowFocused && !error;
  const dismissError = () => {
    setDismissed(state.errorSeq);
    setLocalError(null);
    void overlayCommands.cancel().catch(() => {});
  };
  // Esc on the error card is Close: it always dismisses, even if cancel fails (vf-31).
  const cancelKey = error !== null ? dismissError : on.cancel;
  // vb-d192-M1: while a take is up (listening, rewriting, a draft not being fixed) Esc is the core's
  // (overlay_esc), as the hook's is. So is the context state's (vb-d192-M2): there the core's Esc keeps
  // the words as dictation, where cancel would drop the take. Elsewhere it is as it was: the error card
  // closes, a notice and the work-mode prompt cancel, a comment keeps its own, a fix keeps its own.
  const takeUp =
    error === null &&
    !editing &&
    !state.commenting &&
    (state.view === "dictation" ||
      state.view === "context" ||
      state.view === "loading" ||
      state.view === "offer" ||
      state.view === "draft");
  // FB1 (t6-vf-185): with the hook off, a listening pill's Enter is the overlay's to send. accept_draft
  // is the hook's Enter to the core: it ends a dictation, confirms a context and sends an agent take.
  const listening =
    state.view === "dictation" ||
    state.view === "context" ||
    (state.view === "agent" && !state.agentSent && state.agentStopped === null);
  const takeEnter =
    error === null && state.fallback && listening ? () => void run(() => overlayCommands.acceptDraft()) : undefined;
  // The call card's Esc is its own: "Not now" on the question, a dismiss on the notice (CL 1.1).
  const callUp = state.view === "callPrompt";
  useKeyboard(state, {
    ...on,
    cancel: callUp ? call.escape : cancelKey,
    esc: callUp ? call.escape : takeUp ? on.esc : cancelKey,
    takeEnter,
  });
  forgetRects.current = useInteractiveRects(rootRef, state);
  const still = useNoFrames(state, exiting, localError, workAsk, editing, windowFocused, dismissed, dropped, lineKeys);

  if (!state.visible) return <div ref={rootRef} data-testid="overlay-root" data-view="hidden" />;

  const box = state.placement === "over" && state.rect ? highlightBox(state.rect, windowMetrics()) : null;
  const ai = state.view === "context" || state.view === "agent";
  // The work-mode prompt, the agent and the call card are about the whole screen, not the text box. The
  // copied pill is too: the text didn't go into the box, which may be stale by now (t6-vf-93).
  const anchored =
    box &&
    state.view !== "workPrompt" &&
    state.view !== "agent" &&
    state.view !== "copied" &&
    state.view !== "callPrompt";

  return (
    <div
      ref={rootRef}
      className="wo-root"
      data-w-root
      data-area={state.view === "agent" || state.view === "context" ? "agent" : "dictation"}
      data-testid="overlay-root"
      data-view={state.view}
      data-placement={state.placement ?? "centered"}
      data-pulse={state.pulse}
      data-exiting={exiting || undefined}
      data-still={still || undefined}
    >
      {anchored && state.view !== "copied" && state.view !== "partlyTyped" && <div className="w-target-ring wo-ring" aria-hidden="true" style={box} />}
      <section
        className="wo-stack"
        data-centred={anchored ? undefined : true}
        aria-label={t(state.view === "agent" ? "overlay.agentLabel" : "overlay.label")}
        style={anchored ? stackPosition(box) : undefined}
      >
        <Status state={state} needsClick={askForClick} workAsk={workAsk} />
        {askForClick && (
          // r3-F1: Windows refused the overlay the foreground and Whisper never forces it, so the card
          // asks. Clicking anywhere clickable activates the window; this is the obvious place.
          // mousedown keeps focus where it was (the comment box), so typing can start at once.
          <button
            type="button"
            className="w-glass w-glass--pill wo-pill wo-needs-click"
            data-testid="overlay-needs-click"
            data-interactive
            onMouseDown={(e) => e.preventDefault()}
            // The click activates the window; with the hook off (Fallback) the prompt would otherwise
            // wait for the focus event, and the next blur brings it back (t6-vf-185).
            onClick={() => {
              setWindowFocused(true);
              dispatch({ type: "Focused" });
            }}
          >
            <span className="wo-needs-click-dot" aria-hidden="true" />
            {t("overlay.needsClick")}
          </button>
        )}
        {/* The latest event wins: an Error replaces a note at once (t6-vf-135); a note clears the error. */}
        {error ? (
          <ErrorCard
            message={error}
            heard={state.done}
            // cl-audit-OV1: with a finished draft on the card, Copy gives the draft and the
            // user's typed fixes (what Accept was inserting), not the raw words.
            draft={
              state.view === "draft" && state.draftDone && state.draft ? () => edited.current ?? state.draft : undefined
            }
            run={run}
            onClose={dismissError}
          />
        ) : state.view === "callPrompt" ? (
          <CallCard state={state} act={call} dispatch={dispatch} />
        ) : state.view === "learned" ? (
          <LearnedNotices items={state.learned} pasteNote={state.pasteNote} />
        ) : state.view === "copied" ? (
          <div className="w-glass w-glass--pill wo-pill wo-copied" data-testid="overlay-copied">
            {t("overlay.copiedPaste")}
          </div>
        ) : state.view === "partlyTyped" ? (
          // planner #36: a terminal lost the front part way. Nothing to fix or decide, so no buttons.
          <div className="w-glass w-glass--pill wo-pill wo-copied wo-partly" data-testid="overlay-partly-typed">
            <span className="wo-partly-dot" aria-hidden="true" />
            <span className="wo-partly-lead">{t("overlay.partlyTyped")}</span>
            <span className="wo-partly-hint">{t("overlay.partlyTypedHint")}</span>
          </div>
        ) : (
          <div
            className="w-glass w-glass--strong wo-capsule"
            data-ai={ai || undefined}
            data-shape={capsuleShape(state, wordsOff)}
            data-keys={lineKeys || undefined}
            data-dropped={dropped || undefined}
          >
            {!(state.view === "agent" && (state.agentSent || state.agentStopping || state.agentStopped !== null)) && (
              <div className="wo-card" data-ai={ai || undefined}>
                <Card
                  state={state}
                  run={run}
                  on={on}
                  onEdit={(text) => (edited.current = text)}
                  onEditing={setEditing}
                  workAsk={workAsk}
                  onEndComment={() => {
                    dispatch({ type: "Commenting", on: false });
                    // runtime-2's end_comment, by name until its bindings merge; missing = local only (vf-28).
                    void invoke("end_comment").catch(() => {});
                  }}
                />
              </div>
            )}
            {isWriting(state) ? <Nib still={!state.visible} /> : <VoiceLine state={lineState(state)} />}
            {state.view !== "workPrompt" && (
              // Keyed on the count so every ContextConfirmed fires one ripple.
              <Pulse key={state.pulse} pulsing={state.pulse > 0} className="wo-pulse">
                <Pill state={state} keys={keys} editing={editing} onClose={on.cancel} />
              </Pulse>
            )}
          </div>
        )}
      </section>
    </div>
  );
}

/** Below the text box when the stack fits there, above it otherwise; kept inside the window. */
function stackPosition(box: Box): CSSProperties {
  const left = Math.max(8, Math.min(box.left, window.innerWidth - STACK_WIDTH - 8));
  const below = box.top + box.height + STACK_GAP;
  return below + 160 <= window.innerHeight
    ? { left, top: below }
    : { left, bottom: Math.max(8, window.innerHeight - box.top + STACK_GAP) };
}

function Card({
  state,
  run,
  on,
  onEdit,
  onEditing,
  onEndComment,
  workAsk,
}: {
  state: OverlayState;
  run: Run;
  on: Actions;
  onEdit: (text: string | null) => void;
  onEditing: (editing: boolean) => void;
  onEndComment: () => void;
  workAsk: WorkAsk;
}) {
  const { t } = useTranslation();
  // Live words off (AI models): no words arrive while listening, and the wait after Enter is the writing.
  const wordsOff = useRunning(state.visible)?.find((f) => f.feature === "live_speech")?.choice.source === "off";
  switch (state.view) {
    case "dictation":
      return (
        <>
          {/* The style on the card's top line; the draft has it in its own head. */}
          <p className="wo-mode" data-testid="overlay-mode" title={modeName(state.mode ?? t("overlay.basicMode"))}>
            {modeName(state.mode ?? t("overlay.basicMode"))}
          </p>
          {state.placement === "centered" && <p className="wo-nobox">{t("overlay.noTextBox")}</p>}
          <LiveText done={state.done} partial={state.partial} wordsOff={wordsOff} />
        </>
      );
    case "context":
      return (
        <>
          <Head icon={<Sparkles size={16} aria-hidden="true" />} ai>
            {t("overlay.contextHead")}
          </Head>
          {state.context ? (
            <p className="wo-text wo-scroll" data-testid="overlay-context">
              {state.context}
            </p>
          ) : (
            <p className="wo-text wo-faint">{t("overlay.contextListening")}</p>
          )}
        </>
      );
    case "loading": {
      const waiting = t(wordsOff && !state.done ? "overlay.writingDown" : "overlay.loading");
      return (
        <>
          <p className="wo-head">{waiting}</p>
          {state.done && <p className="wo-text wo-scroll">{state.done}</p>}
          <div className="wo-actions">
            <Button variant="secondary" size="sm" data-interactive onClick={on.acceptPlain}>
              {t("overlay.insertPlain")}
            </Button>
          </div>
        </>
      );
    }
    case "offer":
      return (
        <>
          <p className="wo-head">{t(state.offer?.redraft ? "overlay.offerRedrafting" : "overlay.offerTidying")}</p>
          <p className="wo-text wo-scroll" data-testid="overlay-offer">
            {state.draft}
          </p>
          <div className="wo-actions">
            <Button variant="secondary" size="sm" data-interactive onClick={on.accept}>
              {t(state.offer?.redraft ? "overlay.insertLastDraft" : "overlay.insertPlain")}
            </Button>
          </div>
        </>
      );
    case "draft":
      return <Draft state={state} run={run} on={on} onEdit={onEdit} onEditing={onEditing} onEndComment={onEndComment} />;
    case "workPrompt":
      return (
        <>
          <p className="wo-text">{workPromptText(t, state, workAsk)}</p>
          <div className="wo-actions">
            <Button variant="ghost" size="sm" data-interactive disabled={workAsk === "asking"} onClick={() => on.answer(false)}>
              {t("overlay.notNow")}
            </Button>
            <Button variant="primary" size="sm" data-interactive disabled={workAsk === "asking"} onClick={() => on.answer(true)}>
              {t("overlay.activate")}
            </Button>
          </div>
        </>
      );
    case "agent":
      return (
        <div data-testid="overlay-agent">
          <div className="wo-agent-head">
            <Head icon={<Sparkles size={16} aria-hidden="true" />} ai>
              {t("overlay.agentHead")}
            </Head>
            {/* Stop all is a brake: one press, from here too (decision 71). Its own key, not Esc. */}
            <button type="button" className="wo-stop-all" data-interactive onClick={on.stopAll}>
              <OctagonX size={14} strokeWidth={2} aria-hidden="true" />
              {t("overlay.stopAll")}
              <Kbd keys="Shift+Esc" />
            </button>
          </div>
          <p className={state.agentText ? "wo-text wo-scroll" : "wo-text wo-faint"}>
            {state.agentText || t("overlay.agentListening")}
          </p>
        </div>
      );
  }
}

function Head({ icon, ai, children }: { icon: ReactNode; ai?: boolean; children: ReactNode }) {
  return (
    <p className="wo-head" data-ai={ai || undefined}>
      <span className="wo-head__icon">{icon}</span>
      <span>{children}</span>
    </p>
  );
}

function LiveText({ done, partial, wordsOff }: { done: string; partial: string; wordsOff: boolean }) {
  const { t } = useTranslation();
  const ref = useStickToBottom<HTMLParagraphElement>([done, partial]);
  if (!done && !partial) {
    return <p className="wo-text wo-faint">{t(wordsOff ? "overlay.wordsAfterEnter" : "overlay.listening")}</p>;
  }
  return (
    <p ref={ref} className="wo-text wo-scroll wo-live" data-testid="overlay-live" dir="auto">
      {liveWords(done, partial)}
    </p>
  );
}

/** Each word arrives on its own, keyed by its place so one already shown never plays again; the newest (not yet
 * settled) are greyer. Spaces stay plain text, so lines break as they did, and each word stays a plain inline
 * span: a box of its own (inline-block) would lay Hebrew or Arabic words out left to right. */
function liveWords(done: string, partial: string) {
  const split = (text: string, faint: boolean) =>
    text
      .split(/(\s+)/)
      .filter(Boolean)
      .map((part) => ({ part, faint }));
  return [...split(done, false), ...split(partial, true)].map(({ part, faint }, i) =>
    /^\s/.test(part) ? (
      part
    ) : (
      <span key={i} className={faint ? "wo-word wo-faint" : "wo-word"}>
        {part}
      </span>
    ),
  );
}

function Draft({
  state,
  run,
  on,
  onEdit,
  onEditing,
  onEndComment,
}: {
  state: OverlayState;
  run: Run;
  on: Actions;
  onEdit: (text: string | null) => void;
  onEditing: (editing: boolean) => void;
  onEndComment: () => void;
}) {
  const { t } = useTranslation();
  // The model-free tidy of what was said (Dictation AI), pasted by the core in place of the draft:
  // commands.useMyWords() (runtime-2 839a883), by name until these bindings carry it. Offered only
  // on a flagged draft.
  const onUseMyWords = () =>
    void run(async () => {
      const fromBindings = optionalCommand("useMyWords");
      if (fromBindings) return (await fromBindings()) as Result;
      await invoke("use_my_words");
      return { status: "ok" as const };
    });
  const ref = useStickToBottom<HTMLParagraphElement>([state.draft]);
  const [comment, setComment] = useState(state.comment);
  // t10 W5: the finished draft is fixed by typing. A new or rewritten draft starts over.
  const [text, setText] = useState(state.draft);
  const editing = useRef(false);
  // The overlay hears whether a fix has the keys too, for the pill's Esc hint (d192).
  const markEditing = (on: boolean) => {
    editing.current = on;
    onEditing(on);
  };
  useEffect(() => () => onEditing(false), []);
  useEffect(() => {
    setText(state.draft);
    onEdit(null);
    markEditing(false);
  }, [state.draft]);
  // The core's Enter hook would insert the draft as the model wrote it: start_draft_edit hands the
  // keys to the overlay first (as start_comment does; Dict Backend t10-3). Once per draft; calling
  // it again is harmless.
  const startEditing = () => {
    if (editing.current) return;
    markEditing(true);
    handOff(() => overlayCommands.startDraftEdit());
  };
  // cl-read-dH2-L2: a failed hand-off is shown in the error card, as any failed command is. The card
  // takes the draft box's place, so the box comes back as a fresh one that is not editing: the next
  // keystroke (or a return to the box) asks the core again, which is harmless where the core has
  // the keys already, and backing out ends the edit again. Only a failure is reported: a hand-off
  // that works must not clear another command's error (a failed Accept shown just before).
  const handOff = (call: () => Promise<Result>) => {
    void (async () => {
      let failure: string | null = null;
      try {
        const r = await call();
        if (r.status === "error") failure = r.error;
      } catch (err) {
        failure = String(err);
      }
      if (failure === null) return;
      const error = failure;
      void run(async () => ({ status: "error" as const, error }));
    })();
  };
  const inputRef = useRef<HTMLInputElement>(null);

  // Spoken comments (CommentText) replace what is in the box.
  useEffect(() => setComment(state.comment), [state.comment]);
  useEffect(() => {
    if (!state.commenting) return;
    // A comment ends a fix in the core (start_comment).
    markEditing(false);
    inputRef.current?.focus();
  }, [state.commenting]);

  const submit = (e?: FormEvent) => {
    e?.preventDefault();
    const text = comment.trim();
    if (text) void run(() => overlayCommands.submitComment(text));
  };

  return (
    <>
      <p className="wo-head">{t("overlay.draftHead", { mode: modeName(state.mode ?? t("overlay.basicMode")) })}</p>
      {state.placement === "centered" && <p className="wo-nobox">{t("overlay.noTextBox")}</p>}
      {state.draftDone && !state.commenting ? (
        <textarea
          className="wo-text wo-scroll wo-draft wo-draft--edit"
          data-testid="overlay-draft"
          data-interactive
          aria-label={t("overlay.draftLabel")}
          spellCheck
          value={text}
          onFocus={startEditing}
          onBlur={(e) => {
            // Backed out with nothing fixed (focus left the overlay): end_draft_edit gives the keys
            // back to the app and re-arms the Enter hook. A fixed draft keeps them, so Enter can't
            // insert the unfixed one; Accept, Discard or a comment end the edit in the core.
            const root = e.currentTarget.closest("[data-testid=overlay-root]");
            const within = e.relatedTarget instanceof Node && root?.contains(e.relatedTarget);
            if (!editing.current || within || text !== state.draft) return;
            markEditing(false);
            handOff(() => overlayCommands.endDraftEdit());
          }}
          onChange={(e) => {
            startEditing();
            setText(e.target.value);
            onEdit(e.target.value);
          }}
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              // Esc leaves the fix, never the dictation (vc-t10-4-M1): the draft goes back to what
              // the model wrote and the keys go back to the app. Only a second Esc discards.
              e.preventDefault();
              e.stopPropagation();
              setText(state.draft);
              onEdit(null);
              if (editing.current) {
                markEditing(false);
                handOff(() => overlayCommands.endDraftEdit());
              }
              e.currentTarget.blur();
              return;
            }
            // Enter inserts (the fixed text if it was fixed); Shift+Enter is a new line.
            if (e.key !== "Enter" || e.shiftKey || e.nativeEvent.isComposing) return;
            e.preventDefault();
            on.accept();
          }}
        />
      ) : (
        <p
          ref={ref}
          className="wo-text wo-scroll wo-draft"
          data-testid="overlay-draft"
          data-streaming={!state.draftDone || undefined}
          data-dimmed={state.commenting || undefined}
          aria-busy={!state.draftDone}
        >
          {state.draft}
        </p>
      )}
      {state.untidied && (
        <p className="wo-missing" data-testid="overlay-untidied">
          {t(state.offer?.redraft ? "overlay.commentNotApplied" : "overlay.notTidied")}
        </p>
      )}
      {state.draftDone && state.missing.length > 0 && (
        // Quiet, not an alarm: the draft is offered as usual; the way back to the user's own
        // words sits beside the note, and only here (planner #29/#30, ruling).
        <div className="wo-missing-row">
          <p className="wo-missing" data-testid="overlay-missing">
            {missingLine(t, state)}
          </p>
          {!state.commenting && (
            <Button variant="ghost" size="sm" data-interactive onClick={onUseMyWords}>
              {t("overlay.useMyWords")}
            </Button>
          )}
        </div>
      )}
      {state.commenting && (
        <form className="wo-comment" onSubmit={submit}>
          <TextField
            ref={inputRef}
            label={t("overlay.commentLabel")}
            hint={t("overlay.commentHint")}
            data-interactive
            value={comment}
            onChange={(e) => setComment(e.target.value)}
            onKeyDown={(e) => {
              // Esc ends commenting and keeps the draft; it never discards it (vf-25).
              if (e.key !== "Escape") return;
              e.preventDefault();
              e.stopPropagation();
              onEndComment();
            }}
          />
        </form>
      )}
      <div className="wo-actions">
        <Button variant="ghost" size="sm" data-interactive onClick={on.cancel}>
          {t("overlay.discard")}
        </Button>
        {state.commenting ? (
          <Button variant="primary" size="sm" data-interactive disabled={!comment.trim()} onClick={() => submit()}>
            {t("overlay.rewrite")}
          </Button>
        ) : (
          <>
            <Button variant="ghost" size="sm" data-interactive disabled={!state.draftDone} onClick={on.startComment}>
              {t("overlay.comment")}
            </Button>
            <Button variant="primary" size="sm" data-interactive disabled={!state.draftDone} onClick={on.accept}>
              {t(state.placement === "centered" ? "overlay.copy" : "overlay.accept")}
            </Button>
          </>
        )}
      </div>
    </>
  );
}

function Pill({
  state,
  keys,
  editing,
  onClose,
}: {
  state: OverlayState;
  keys: Keys;
  editing: boolean;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  // A hint is its key: with the key unknown there is nothing to say.
  const hint = (k: string | undefined, label: string) =>
    k ? (
      <span className="wo-hint">
        <Kbd keys={k} />
        <span>{label}</span>
      </span>
    ) : null;
  // d192: while a plain take has Esc, it ends the take: "Esc  Cancel". With the hook off (fallback) Esc is
  // not ours, so the keybind stands beside it: "Esc or <keybind>  Cancel". A long take's first Esc asks for a second in the same place, so
  // nothing else in the stack moves.
  const escHint = (label: string, keybind?: string) =>
    state.escPending ? (
      <span className="wo-hint wo-esc-pending" data-testid="overlay-esc-pending">
        {t("overlay.escAgain")}
      </span>
    ) : (
      <span className="wo-hint">
        <Kbd keys="Esc" />
        {keybind && state.fallback && (
          <>
            <span>{t("overlay.or")}</span>
            <Kbd keys={keybind} />
          </>
        )}
        <span>{label}</span>
      </span>
    );
  // Where this take goes: named when it leaves the PC, "On this PC" when the core says it doesn't.
  const running = useRunning(state.visible);
  const away = elsewhere(running, state.view);
  // Speech alone off the PC is "Heard by"; once the words or the agent's ask go there, "Goes to".
  const writing = running?.find((f) => f.feature === "writing");
  const onlyHeard = state.view !== "agent" && (!writing || writing.choice.source === "off" || writing.runs_on.local);
  const where = away === null ? null : (
    <span className="wo-where" data-testid="overlay-where" data-away={away ? true : undefined}>
      {away ? t(onlyHeard ? "overlay.heardBy" : "overlay.goesTo", { name: away }) : t("overlay.onPc")}
    </span>
  );
  let body: ReactNode;
  if (state.view === "agent" && state.agentStopping) {
    // d204: Stop all has started and not ended. It says stopped only once the jobs have stopped;
    // until then nothing to do here but Close (Esc's cancel), so no take, hints or Stop all.
    body = (
      <>
        <StatusDot hue="coral" live>
          {t("overlay.stopping")}
        </StatusDot>
        <span aria-hidden="true" />
        <Button variant="ghost" size="sm" data-interactive onClick={onClose}>
          {t("overlay.close")}
        </Button>
      </>
    );
  } else if (state.view === "agent" && state.agentStopped !== null) {
    body = (
      <span className="wo-sent wo-stopped">
        <OctagonX size={15} aria-hidden="true" />
        {state.agentStopped > 0 ? t("overlay.stopped", { count: state.agentStopped }) : t("overlay.stoppedNothing")}
      </span>
    );
  } else if (state.view === "agent" && state.agentSent) {
    body = (
      <span className="wo-sent">
        <Check size={15} aria-hidden="true" />
        {t("overlay.agentSent")}
      </span>
    );
  } else if (state.view === "agent") {
    body = (
      <>
        {/* Decision 70: Enter, or the agent key again, sends; Esc cancels. */}
        <span className="wo-hint">
          <Kbd keys="Enter" />
          {/* With the hook off Enter is not ours, so the agent key stands beside it. */}
          {state.fallback && keys.agent && (
            <>
              <span>{t("overlay.or")}</span>
              <Kbd keys={keys.agent} />
            </>
          )}
          <span>{t("overlay.send")}</span>
        </span>
        {hint("Esc", t("overlay.cancel"))}
        {where}
      </>
    );
  } else if (state.view === "context") {
    body = (
      <>
        {hint("Enter", t("overlay.confirm"))}
        {hint(keys.dictation, t("overlay.cancel"))}
        {where}
        <span className="wo-who" data-ai>
          {t("overlay.heyWhisper")}
        </span>
      </>
    );
  } else if (state.view === "loading") {
    body = (
      <>
        {escHint(t("overlay.cancel"))}
      </>
    );
  } else if (state.view === "draft" && state.commenting) {
    body = (
      <>
        <span className="wo-faint">{t("overlay.commentListening")}</span>
        {hint("Enter", t("overlay.rewrite"))}
      </>
    );
  } else if (state.view === "draft") {
    body = (
      <>
        {hint("Enter", t(state.placement === "centered" ? "overlay.copy" : "overlay.accept"))}
        {/* A fix has Esc while it lasts (it undoes the fix), so only the keybind discards then. */}
        {editing ? hint(keys.dictation, t("overlay.discard")) : escHint(t("overlay.discard"), keys.dictation)}
        {where}
      </>
    );
  } else {
    body = (
      <>
        {hint("Enter", t("overlay.draft"))}
        {escHint(t("overlay.cancel"), keys.dictation)}
        {where}
      </>
    );
  }
  return <div className="wo-pill">{body}</div>;
}

// Ruled for t6 Tasks 10 and 1; shown only once the generated bindings have them.
const retryCommand = optionalCommand("overlayRetry");
const openSettingsCommand = optionalCommand("overlayOpenSettings");

/** What the line shows for a view; null = no line (the work mode prompt has nothing live). */
function lineState(s: OverlayState): LineState | null {
  switch (s.view) {
    case "dictation":
      return "listening";
    case "context":
      return "context";
    case "agent":
      if (s.agentStopping) return "thinking";
      if (s.agentStopped !== null) return "idle";
      return s.agentSent ? "done" : "context";
    case "draft":
      // A spoken comment is heard; a ready draft has nothing live.
      return s.commenting ? "listening" : null;
    default:
      return null;
  }
}

/** The model is writing: five dots take the line's place. */
const isWriting = (s: OverlayState) => s.view === "loading" || (s.view === "draft" && !s.draftDone && !s.commenting);

/** The capsule's size: only the line until the first words, a small one while waiting on the model, a chip for what
 * the agent ended with, and the card for everything with something to read or press. */
function capsuleShape(s: OverlayState, wordsOff: boolean): "line" | "writing" | "chip" | "card" {
  if (s.view === "agent" && (s.agentSent || s.agentStopping || s.agentStopped !== null)) return "chip";
  if (s.view === "loading") return "writing";
  // With live words off none will come, and a card with no text box to put them in says so: both stay cards.
  const waiting = s.view === "dictation" && !s.done && !s.partial && !s.escPending;
  return waiting && !wordsOff && s.placement !== "centered" ? "line" : "card";
}

/** The loops the nib writes across the pill (5-DAYLIGHT pen mark 7): one path, drawn as the nib runs along it. */
const LOOPS = Array.from({ length: 126 }, (_, i) => {
  const u = i / 125;
  const x = 10 + u * 176 + Math.sin(u * 50) * 7;
  const y = 28 - Math.cos(u * 50) * 8 * (0.55 + 0.45 * Math.sin(u * 9));
  return `${i ? "L" : "M"}${x.toFixed(1)} ${y.toFixed(1)}`;
}).join("");

/** Cleaning up: a small nib writes. CSS alone moves it, in steps of 30 a second; `still` holds it. */
function Nib({ still }: { still: boolean }) {
  return (
    <svg className="wo-nib" viewBox="0 0 200 44" width="200" height="44" aria-hidden="true" data-still={still || undefined}>
      <path className="wo-nib__ink" d={LOOPS} pathLength="1" />
      <g className="wo-nib__pen" style={{ offsetPath: `path("${LOOPS}")` }}>
        <path d="M0 0L-6.5-13L-4-22H4L6.5-13ZM0-2V-11" transform="rotate(35.5)" />
      </g>
    </svg>
  );
}

/** A confirmed paste: a copy of the card falls toward the text box. A copy, because the core hides the overlay at
 * once and the card's state is gone before a frame is drawn. False when nothing moves (reduced motion, no card). */
function dropCard(root: HTMLElement | null): boolean {
  const card = root?.querySelector<HTMLElement>(".wo-capsule");
  if (!card || window.matchMedia?.("(prefers-reduced-motion: reduce)").matches) return false;
  const { left, top, width, height } = card.getBoundingClientRect();
  const ghost = card.cloneNode(true) as HTMLElement;
  // The copy is a picture: nothing in it is found, read out or pressed.
  for (const el of [ghost, ...Array.from(ghost.querySelectorAll<HTMLElement>("*"))])
    for (const name of ["data-testid", "data-interactive", "role", "id"]) el.removeAttribute(name);
  ghost.setAttribute("aria-hidden", "true");
  ghost.setAttribute("inert", "");
  ghost.classList.add("wo-drop");
  Object.assign(ghost.style, { left: `${left}px`, top: `${top}px`, width: `${width}px`, height: `${height}px` });
  // Up, unless the card sits above the box (its stack is pinned by the bottom).
  const down = !!card.closest<HTMLElement>(".wo-stack")?.style.bottom;
  ghost.style.setProperty("--wo-drop-y", down ? "190px" : "-190px");
  document.body.append(ghost);
  setTimeout(() => ghost.remove(), DROP_MS);
  return true;
}

/** The line, fed the live mic levels while the core sends them. Its own component so 20 Hz updates
 * re-render only the line. It carries no words: the hints and the status region say the state. */
function VoiceLine({ state }: { state: LineState | null }) {
  const [levels, setLevels] = useState<number[] | null>(null);
  useEffect(() => {
    let quiet: ReturnType<typeof setTimeout> | undefined;
    const off = listen(MIC_LEVEL_EVENT, (e) => {
      if (nextLevels(IDLE_WAVE, e.payload) === null) return; // not a level payload
      setLevels((l) => nextLevels(l ?? IDLE_WAVE, e.payload) ?? l);
      clearTimeout(quiet);
      quiet = setTimeout(() => setLevels(null), 500); // no level for half a second: back to flat
    });
    return () => {
      clearTimeout(quiet);
      void off.then((f) => f());
    };
  }, []);
  if (!state) return null;
  const low = state === "done" || state === "idle";
  return (
    <div className="wo-line">
      <Line
        state={state}
        values={state === "listening" ? (levels ?? IDLE_WAVE) : undefined}
        level={state === "context" && levels ? Math.max(...levels) : undefined}
        height={low ? 12 : state === "listening" ? 36 : 28}
        label=""
      />
      {/* Listening: two echoes of the same line, the same colour, lighter and lower. */}
      {state === "listening" &&
        [0.6, 0.35].map((part) => (
          <Line key={part} className="wo-echo" state={state} values={(levels ?? IDLE_WAVE).map((v) => v * part)} height={36} label="" />
        ))}
    </div>
  );
}

function ErrorCard({
  message,
  heard,
  draft,
  onClose,
  run,
}: {
  message: string;
  heard: string;
  draft?: () => string;
  onClose: () => void;
  run: Run;
}) {
  const { t } = useTranslation();
  // vb-dfcard-L1: a Copy that fails says so and puts the words on the card, so they can be copied by
  // hand before Close drops the take. Copy again retries; once it works the button reads Copied.
  const [copy, setCopy] = useState<"idle" | "copied" | "failed">("idle");
  const [words, setWords] = useState("");
  const failedId = useId();
  const { kind, detail, settings, retry } = describeError(message);
  // cl-audit-OV1: the draft with the user's fixes when there is one, else the words heard.
  const copyable = draft !== undefined || heard !== "";
  const copyWords = () => {
    const text = draft ? draft() : heard;
    setWords(text);
    return writeText(text).then(
      () => setCopy("copied"),
      () => setCopy("failed"),
    );
  };
  return (
    <>
      <div className="w-glass w-glass--strong wo-card wo-error" role="alert">
        <p className="wo-head">{t(`overlay.errors.${kind}.title`)}</p>
        <Line state="error" height={10} label="" />
        <p className="wo-text">
          {t(`overlay.errors.${kind}.fix`)} {t("overlay.nothingTyped")}
        </p>
        {detail && <p className="wo-detail">{detail}</p>}
        {copyable && (
          // Polite, and there from the start so the line is announced when it fills; the card itself
          // is the alert. Empty (and taking no room) until a copy fails.
          <p id={failedId} className="wo-copy-failed" role="status">
            {copy === "failed" ? t("overlay.copyFailed") : ""}
          </p>
        )}
        {copy === "failed" && (
          <textarea
            className="wo-text wo-scroll wo-heard"
            data-testid="overlay-error-heard"
            data-interactive
            readOnly
            spellCheck={false}
            aria-labelledby={failedId}
            value={words}
          />
        )}
        <div className="wo-actions">
          {copyable && (
            <Button variant="secondary" size="sm" data-interactive data-testid="overlay-copy" onClick={copyWords}>
              {copy === "copied" ? t("overlay.copied") : t(draft ? "overlay.copyDraft" : "overlay.copyHeard")}
            </Button>
          )}
          {openSettingsCommand && settings && (
            <Button variant="ghost" size="sm" data-interactive onClick={() => void run(openSettingsCommand)}>
              {t("overlay.openSettings")}
            </Button>
          )}
          <Button variant="ghost" size="sm" data-interactive onClick={onClose}>
            {t("overlay.close")}
          </Button>
          {retryCommand && retry && (
            <Button variant="primary" size="sm" data-interactive onClick={() => void run(retryCommand)}>
              {t("overlay.retry")}
            </Button>
          )}
        </div>
      </div>
    </>
  );
}

/** The call card's line in each phase. A failed card is an alert and says itself. */
const CALL_SAID: Record<CallPhase, string | null> = { ask: "title", starting: "startingAnnounce", started: "recording", failed: null };

/** One polite announcement per state change; live words are not announced (too fast to follow). */
/** What the work-mode card says: its question, or how its "Turn on" is going. */
function workPromptText(t: TFunction, state: OverlayState, workAsk: WorkAsk): string {
  if (workAsk === "asking") return t("meetings.workMode.turningOn");
  if (workAsk === "failed") return t("firstrun.done.tryFailed");
  return t(state.workFeature === "agent" ? "overlay.workPromptAgent" : "overlay.workPrompt");
}

function Status({ state, needsClick, workAsk }: { state: OverlayState; needsClick: boolean; workAsk: WorkAsk }) {
  const { t } = useTranslation();
  let msg: string;
  if (state.view === "agent")
    msg = state.agentStopping
      ? t("overlay.stopping")
      : state.agentStopped !== null
        ? state.agentStopped > 0
          ? t("overlay.stopped", { count: state.agentStopped })
          : t("overlay.stoppedNothing")
        : state.agentSent
          ? t("overlay.agentSent")
          : t("overlay.agentLabel");
  else if (state.view === "context") msg = t("overlay.contextHead");
  else if (state.view === "loading") msg = t("overlay.loading");
  else if (state.view === "offer") msg = t(state.offer?.redraft ? "overlay.offerRedrafting" : "overlay.offerTidying");
  else if (state.view === "draft")
    msg = !state.draftDone
      ? t("overlay.drafting")
      : state.missing.length > 0
        ? `${t("overlay.draftReady")} ${missingLine(t, state)}`
        : t("overlay.draftReady");
  else if (state.view === "workPrompt") msg = workPromptText(t, state, workAsk);
  else if (state.view === "copied") msg = t("overlay.copiedPaste");
  else if (state.view === "partlyTyped") msg = t("overlay.partlyTypedStatus");
  else if (state.view === "learned") {
    const last = state.learned[state.learned.length - 1];
    // vc-hunt-M22 (5): the notice can't take focus and soon goes, so it says where to answer it.
    const word = last ? `${t(last.active ? "overlay.learnedActive" : "overlay.learned", { word: last.text })}. ${t("overlay.learnedWhere")}` : "";
    // vb-hunt-d-M3: what the insert left to do is said first; the notice only adds to it.
    msg = [state.pasteNote && t(PASTE_NOTE[state.pasteNote]), word].filter(Boolean).join(" ");
  }
  else if (state.view === "callPrompt") {
    // cl-read18-M1: the card takes no focus, so this says what it says, never "Listening".
    const key = CALL_SAID[state.callPhase];
    msg = key ? t(`overlay.callPrompt.${key}`, { app: isolate(state.callApp ?? "") }) : "";
  }
  else if (state.pulse > 0) msg = t("overlay.contextAdded");
  else msg = t("overlay.listening");
  // d192: the pill's "Press Esc again to cancel", said politely; when it ends, the card's line follows.
  if (state.escPending && (state.view === "dictation" || state.view === "loading" || state.view === "offer" || state.view === "draft") && !state.commenting)
    msg = t("overlay.escAgain");
  // The click prompt leads, and what the card says still follows (t6-vf-177). An error card hides
  // the prompt and announces itself, so then the prompt isn't said.
  // The prompt's words come from its own key, so the two can't drift; the locale's needsClickStatus
  // says how they join (t6-vf-179, t6-vf-186).
  if (needsClick) msg = t("overlay.needsClickStatus", { prompt: t("overlay.needsClick"), status: msg });
  return (
    <div role="status" className="wo-sr-only">
      {msg}
    </div>
  );
}

/** Keeps long live text and drafts scrolled to their newest words. */
function useStickToBottom<T extends HTMLElement>(deps: unknown[]) {
  const ref = useRef<T>(null);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const stick = () => {
      el.scrollTop = el.scrollHeight;
    };
    stick();
    // The card is still growing when the words land: stick again at each new height.
    if (typeof ResizeObserver === "undefined") return;
    const grown = new ResizeObserver(stick);
    grown.observe(el);
    return () => grown.disconnect();
  }, deps);
  return ref;
}

/**
 * Enter and Escape when the overlay has focus (elevated target or dead hook: D1-WINDOWS makes it
 * focusable). Normally the core's Enter hook drives these and the overlay never has focus.
 */
function useKeyboard(state: OverlayState, act: Actions) {
  const latest = useRef({ state, act });
  latest.current = { state, act };
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const { state: s, act: a } = latest.current;
      if (!s.visible || e.defaultPrevented) return;
      if (e.key === "Escape" && e.shiftKey && s.view === "agent") {
        // t6-31: Shift+Esc in agent mode is Stop all (decision 71), then the take ends.
        e.preventDefault();
        a.stopAll();
      } else if (e.key === "Escape") {
        e.preventDefault();
        a.esc();
      } else if (
        e.key === "Enter" &&
        !(e.target instanceof HTMLButtonElement) &&
        !(e.target instanceof HTMLInputElement) &&
        !(e.target instanceof HTMLTextAreaElement)
      ) {
        // vb-fb1-L1: one press, one step. A key still held never accepts what comes after.
        if (e.repeat) return;
        if (a.takeEnter) a.takeEnter();
        else if (s.view === "draft" && s.draftDone && !s.commenting) a.accept();
        // The core counts this only once the offer has been drawn a moment.
        else if (s.view === "offer") a.accept();
        else if (s.view === "loading") a.acceptPlain();
        else if (s.view === "workPrompt") a.answer(true);
        else return;
        e.preventDefault();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);
}

/** Sends the clickable areas to the core after every layout change, so the rest stays click-through. */
/** An element's clickable box in CSS px, the card's glide-in included (geometry.ts `reachBox`). */
function clickBox(el: HTMLElement): Box {
  const drawn = el.getBoundingClientRect();
  const card = el.closest<HTMLElement>(".wo-stack");
  if (!card) return drawn;
  const { transform, transformOrigin } = getComputedStyle(card);
  return reachBox(drawn, card.getBoundingClientRect(), transform, transformOrigin);
}

/** No frame within this after a change: every motion is set to its end. */
const FRAME_WAIT_MS = 150;

/**
 * True while the window draws no frames in time. Entrances start transparent and small, so a motion
 * must never be what makes something visible: after each change a frame is asked for, and if none
 * comes a plain timer says so and the CSS ends every motion at once (`data-still`).
 */
function useNoFrames(...changes: unknown[]): boolean {
  const [none, setNone] = useState(false);
  const waiting = useRef(new Set<number>());
  useEffect(() => {
    // Every change has a check of its own, so an earlier one's frame can't answer for it. No check
    // is cleared by a later change, so a stream of changes can't keep putting one off.
    const timer = window.setTimeout(() => {
      waiting.current.delete(timer);
      setNone(true);
    }, FRAME_WAIT_MS);
    waiting.current.add(timer);
    requestAnimationFrame(() => {
      // A late frame changes nothing: what was ended stays ended until the next change.
      if (!waiting.current.delete(timer)) return;
      clearTimeout(timer);
      setNone(false);
    });
    // The same number of values on every render.
  }, changes);
  useEffect(() => {
    const timers = waiting.current;
    return () => {
      timers.forEach((timer) => clearTimeout(timer));
      timers.clear();
    };
  }, []);
  return none;
}

function useInteractiveRects(rootRef: RefObject<HTMLDivElement>, state: OverlayState): (now?: boolean) => void {
  const last = useRef<string | null>(null);
  const report = useCallback(() => {
    const dpr = window.devicePixelRatio || 1;
    // Disabled controls aren't clickable, so clicks there reach the app beneath (vf-26).
    const els = rootRef.current?.querySelectorAll<HTMLElement>("[data-interactive]:not(:disabled)") ?? [];
    const shown = Array.from(els).filter((el) => !el.closest("[data-dropped]"));
    const rects = shown.map((el) => toPhysical(clickBox(el), dpr)).filter((r) => r.width > 0 && r.height > 0);
    const key = JSON.stringify(rects);
    if (key === last.current) return;
    last.current = key;
    void emit(OVERLAY_RECTS_EVENT, { rects }).catch(() => {});
  }, [rootRef]);

  useLayoutEffect(report, [report, state]);
  // Stale rects block clicks or let them through (vf-22): measure again after any DOM change
  // (a local error swapping buttons, label widths), after the glide settles, and once fonts load.
  useEffect(() => {
    const root = rootRef.current;
    const ro = new ResizeObserver(report);
    const mo = new MutationObserver(report);
    if (root) {
      ro.observe(root);
      // Not `style`: the wave bars change it ~25 times a second (vf-30).
      mo.observe(root, {
        subtree: true,
        childList: true,
        characterData: true,
        attributes: true,
        attributeFilter: ["disabled", "class", "hidden", "data-view", "data-interactive", "data-shape", "data-keys", "data-dropped", "data-still"],
      });
    }
    window.addEventListener("resize", report);
    // The voice line moves all the time and moves no button: skip its events (vf-30b).
    const settled = (e: Event) => {
      if (!(e.target instanceof Element) || !e.target.closest(".wo-line")) report();
    };
    document.addEventListener("animationend", settled);
    document.addEventListener("transitionend", settled);
    void document.fonts?.ready.then(report);
    // Shown again by the core with the same content: its copy of the rects is gone (vf-80).
    // shortcut: that WebView2 fires visibilitychange when the core shows a hidden overlay window is
    // unverified on a real desktop (vf-86); the resend on every Show event covers the same case.
    // Check it in the desktop suite and drop one of the two once one is proven.
    const resend = () => {
      if (document.visibilityState !== "visible") return;
      last.current = null;
      report();
    };
    document.addEventListener("visibilitychange", resend);
    return () => {
      ro.disconnect();
      mo.disconnect();
      window.removeEventListener("resize", report);
      document.removeEventListener("visibilitychange", resend);
      document.removeEventListener("animationend", settled);
      document.removeEventListener("transitionend", settled);
    };
  }, [report, rootRef, state.visible]);
  return useCallback(
    (now?: boolean) => {
      last.current = null;
      if (now) report();
    },
    [report],
  );
}

/** "May have dropped: not, June 6, Priya and 2 more" (at most three named, vf-36). */
function missingLine(t: (key: string, opts?: Record<string, unknown>) => string, state: OverlayState) {
  const { named, more } = capMissing(state.missing);
  const items = named.join(", ");
  return more > 0 ? t("overlay.mayHaveDroppedMore", { items, count: more }) : t("overlay.mayHaveDropped", { items });
}

type Settled = "kept" | "undone";

/** A command's data, or throws its error text. */
async function ok<T>(call: Promise<{ status: "ok"; data: T } | { status: "error"; error: string }>): Promise<T> {
  const r = await call;
  if (r.status === "error") throw r.error;
  return r.data;
}

/** What a clipboard or part-typed insert left the user to do (vb-hunt-d-M3), above any Learned notice. */
const PASTE_NOTE = { copied: "overlay.copiedPaste", partlyTyped: "overlay.partlyTypedStatus" } as const;

/**
 * "Learned 'Oriven' for 'Orivan': Keep / Undo" for each word the insert's fixes taught (t10 W5).
 * A word already in use (the same fix twice) offers only Undo. The one-time after-paste question
 * rides on the notice that asks it. Small and quiet: the core hides the overlay after a few seconds.
 */
function LearnedNotices({ items, pasteNote }: { items: LearnedItem[]; pasteNote: OverlayState["pasteNote"] }) {
  const { t } = useTranslation();
  const [settled, setSettled] = useState<Record<string, Settled>>({});
  const [failed, setFailed] = useState<string | null>(null);
  const [asked, setAsked] = useState(false);
  // vc-t10-4-L2 (4): a row whose Keep or Undo is running. Its buttons are aria-disabled, not disabled, so the
  // pressed one keeps focus, and a press then does nothing.
  const [working, setWorking] = useState<Record<string, boolean>>({});
  const running = useRef(new Set<string>());
  const keyOf = (l: LearnedItem) => `${l.id}|${l.heard}`;
  const settle = async (l: LearnedItem, how: Settled) => {
    const key = keyOf(l);
    if (running.current.has(key)) return;
    running.current.add(key);
    setWorking((w) => ({ ...w, [key]: true }));
    setFailed(null);
    try {
      await ok(how === "kept" ? ipc.settings.wordsKeep(l.id, l.heard) : ipc.settings.wordsUndo(l.id, l.heard));
      setSettled((s) => ({ ...s, [key]: how }));
    } catch {
      // cl-audit-OV2: plain words here; the core's error text is not for the user.
      setFailed(t("overlay.learnedFailed"));
    } finally {
      running.current.delete(key);
      setWorking((w) => ({ ...w, [key]: false }));
    }
  };
  // Yes or Not now to learning after typing; the draft switch is left as the user set it.
  const answer = async (yes: boolean) => {
    setFailed(null);
    try {
      const now = await ok(ipc.settings.wordsLearningGet());
      await ok(ipc.settings.wordsLearningSet(now.from_drafts, yes));
      setAsked(true);
    } catch {
      // cl-audit-OV2: plain words here; the core's error text is not for the user.
      setFailed(t("overlay.learnedFailed"));
    }
  };
  const ask = !asked && items.some((l) => l.ask);
  return (
    <div className="w-glass w-glass--strong wo-card wo-learned" data-testid="overlay-learned">
      {pasteNote && <p className="wo-learned__paste">{t(PASTE_NOTE[pasteNote])}</p>}
      {items.map((l) => {
        const done = settled[keyOf(l)];
        return (
          <div key={keyOf(l)} className="wo-learned__row">
            <p className="wo-learned__text">
              <span className="wo-learned__word">
                {t(l.active ? "overlay.learnedActive" : "overlay.learned", { word: l.text })}
              </span>{" "}
              <span className="wo-learned__from">{t("overlay.learnedFrom", { heard: l.heard })}</span>
            </p>
            {done ? (
              <span className="wo-learned__done">{t(done === "kept" ? "overlay.learnedKept" : "overlay.learnedUndone")}</span>
            ) : (
              <span className="wo-learned__actions">
                <Button
                  variant="ghost"
                  size="sm"
                  data-interactive
                  aria-disabled={working[keyOf(l)] || undefined}
                  onClick={() => void settle(l, "undone")}
                >
                  {t("overlay.learnedUndo")}
                </Button>
                {!l.active && (
                  <Button
                    variant="secondary"
                    size="sm"
                    data-interactive
                    aria-disabled={working[keyOf(l)] || undefined}
                    onClick={() => void settle(l, "kept")}
                  >
                    {t("overlay.learnedKeep")}
                  </Button>
                )}
              </span>
            )}
          </div>
        );
      })}
      {/* vc-hunt-M22 (5): Keep and Undo here are mouse-only and timed; the Words page has both, untimed. */}
      <p className="wo-learned__where">{t("overlay.learnedWhere")}</p>
      {ask && (
        <div className="wo-learned__ask">
          <p>{t("overlay.afterPasteAsk")}</p>
          <span className="wo-learned__actions">
            <Button variant="ghost" size="sm" data-interactive onClick={() => void answer(false)}>
              {t("overlay.afterPasteNo")}
            </Button>
            <Button variant="primary" size="sm" data-interactive onClick={() => void answer(true)}>
              {t("overlay.afterPasteYes")}
            </Button>
          </span>
        </div>
      )}
      {failed && (
        <p className="wo-learned__failed" role="alert">
          {failed}
        </p>
      )}
    </div>
  );
}
