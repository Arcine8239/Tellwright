import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Flag, NotebookPen, Square } from "lucide-react";
import type { CaptureSource, MeetingEvent, MeetingRow, MicGap, TextModelState } from "@/bindings";
import { ipc } from "@/ipc";
import { Button, Chip, EmptyState, Kbd, Pulse, StatusDot } from "@/design/primitives";
import { Line } from "@/design/line/Line";
import { RunsOn } from "@/app/meetings/RunsOn";
import { Notice } from "@/app/meetings/Notice";
import { CaptureNotices } from "@/app/meetings/CaptureNotices";
import { call, logError, useMeetingEvents } from "@/app/meetings/api";
import { clock, newestFirst, notesSaver, type SaveState } from "@/app/meetings/model";
import { useMicLevels } from "@/app/meetings/useMicLevels";
import "./notepad.css";

const STOP_CONFIRM_MS = 3000;

/** The always-on-top notepad beside the call: rough notes, flags, and the meeting clock. */
export const Notepad = () => {
  const { t } = useTranslation();
  const [live, setLive] = useState<MeetingRow | null | undefined>(undefined);
  const [notes, setNotes] = useState("");
  const [flags, setFlags] = useState<number[]>([]);
  const [now, setNow] = useState(Date.now());
  // What the live meeting records, said beside the call when it isn't just the call (VB H1, M1).
  const [capture, setCapture] = useState<{
    source: CaptureSource;
    app: string | null;
    echoCancelled: boolean;
    mic: boolean;
    micName: string | null;
    micFallback: boolean;
    micBlocked: boolean;
  } | null>(null);
  const [callSilent, setCallSilent] = useState(false);
  // The live meeting's mic sends only exact zeros (vc-hunt-M8).
  const [micSilent, setMicSilent] = useState(false);
  // When the live meeting's mic wasn't recorded; an open one means it is lost now (vc-hunt-H1).
  const [micGaps, setMicGaps] = useState<MicGap[]>([]);
  // The meeting notes model (t6 Task 16): "Preparing…" until it is ready, the rule-10 message if it
  // didn't load. Read when the meeting opens, then told by the core as it changes.
  const [notesModel, setNotesModel] = useState<TextModelState | null>(null);
  const [saveState, setSaveState] = useState<SaveState | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [justFlagged, setJustFlagged] = useState(false);
  const [confirmStop, setConfirmStop] = useState(false);
  const confirmTimer = useRef<ReturnType<typeof setTimeout>>();

  useEffect(() => {
    document.title = t("meetings.notepad.windowTitle");
  }, [t]);

  // Notes are saved to the meeting they were typed in, by id: a save that lands just after a stop
  // (from the keybind or the Meetings tab) stays with that meeting and never reaches the next one.
  const liveId = live?.id ?? null;
  const levels = useMicLevels(liveId);
  // The meeting on screen: an earlier meeting's saver still flushes, and says nothing here (t7-vf-09).
  const shownId = useRef(liveId);
  shownId.current = liveId;
  // Made in the effect, not memoized: a left saver never saves again, and a remount (StrictMode, a
  // hot reload) runs the cleanup and then the effect again, which must get a fresh one (t7-vf-27).
  const [saver, setSaver] = useState<ReturnType<typeof notesSaver> | null>(null);
  useEffect(() => {
    if (liveId === null) return;
    const s = notesSaver(
      async (n) => {
        await call(ipc.meeting.meetingNotesSave(liveId, n));
      },
      (st) => {
        if (shownId.current === liveId) setSaveState(st);
      },
    );
    setSaver(s);
    // Switching meetings (or closing) saves what was typed for the old one first, and retries
    // a failed save for a grace after the next meeting is on screen (t7-vf-26).
    return () => {
      setSaver((cur) => (cur === s ? null : cur));
      void s.leave();
    };
  }, [liveId]);

  const loadLive = useCallback(async () => {
    try {
      const rows = newestFirst(await call(ipc.meeting.meetingList()));
      const row = rows.find((r) => r.status === "recording") ?? null;
      if (row) {
        const detail = await call(ipc.meeting.meetingGet(row.id));
        setNotes(detail.notes);
        setFlags(detail.flags);
        setCapture({
          source: detail.capture,
          app: detail.capture_app,
          echoCancelled: detail.echo_cancelled,
          mic: detail.mic_recorded,
          micName: detail.mic_name,
          micFallback: detail.mic_fallback,
          micBlocked: detail.mic_blocked ?? false,
        });
        setCallSilent(detail.call_silent);
        setMicSilent(detail.mic_silent ?? false);
        setMicGaps(detail.mic_gaps ?? []);
        // Only a hint: the notepad works without it.
        void call(ipc.settings.modelsInfo())
          .then((info) => setNotesModel(info.meeting_model?.status ?? null))
          .catch((e) => logError("notes model", e));
      } else {
        setNotes("");
        setFlags([]);
        setCapture(null);
      }
      if (!row) {
        setCallSilent(false);
        setMicSilent(false);
        setMicGaps([]);
      }
      setSaveState(null);
      setLive(row);
      setLoadError(null);
    } catch (e) {
      logError("notepad load", e);
      setLoadError(t("meetings.notepad.loadFailed"));
    }
  }, [t]);

  useEffect(() => void loadLive(), [loadLive]);

  useEffect(() => {
    if (!live) return;
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [live]);

  // Save what's typed before the window hides or closes.
  useEffect(() => {
    if (!saver) return;
    const flush = () => void saver.flush();
    const onHide = () => document.visibilityState === "hidden" && flush();
    window.addEventListener("pagehide", flush);
    document.addEventListener("visibilitychange", onHide);
    return () => {
      window.removeEventListener("pagehide", flush);
      document.removeEventListener("visibilitychange", onHide);
    };
  }, [saver]);

  useMeetingEvents(
    useCallback(
      (e: MeetingEvent) => {
        if (e.type === "Flagged") {
          setFlags((f) => [...f, e.at_ms]);
          setJustFlagged(true);
          setTimeout(() => setJustFlagged(false), 900);
        } else if (e.type === "Started" || e.type === "Stopped") {
          void (saver?.flush() ?? Promise.resolve()).then(loadLive);
        } else if (e.type === "CallSilent" && e.id === liveId) {
          setCallSilent(true);
        } else if ((e.type === "MicSilent" || e.type === "MicHeard") && e.id === liveId) {
          setMicSilent(e.type === "MicSilent");
        } else if (e.type === "RecordingFailed" && e.id === liveId) {
          // Said until the next action: the meeting it stopped is no longer live (vc-hunt-M4).
          setError(t("meetings.capture.recordingFailed", { reason: e.reason }));
        } else if (e.type === "MicLost" && e.id === liveId) {
          setMicGaps((g) => [...g, { lost_ms: e.at_ms, back_ms: null }]);
        } else if (e.type === "MicBack" && e.id === liveId) {
          setMicGaps((g) => g.map((gap) => (gap.back_ms === null ? { ...gap, back_ms: e.at_ms } : gap)));
          // vc-mrec-M2: the mic it came back on is what records now, with its own echo state.
          // vc-mrec-M2-L1: its name as told, even none: the old mic's name would name a mic not recording.
          // PR-1: and it is no longer the start's stand-in.
          setCapture((c) =>
            c ? { ...c, micName: e.mic_name ?? null, micFallback: false, echoCancelled: e.echo_cancelled } : c,
          );
        } else if (e.type === "NotesModel") {
          setNotesModel(e.status);
        }
      },
      [saver, loadLive, liveId, t],
    ),
  );

  const flag = async () => {
    try {
      await call(ipc.meeting.meetingFlag());
      setError(null);
    } catch (e) {
      logError("flag", e);
      setError(t("meetings.errors.flag"));
    }
  };

  // Stopping can't be undone, so the first press asks and a second press within 3 s stops.
  const stop = async () => {
    if (!confirmStop) {
      setConfirmStop(true);
      clearTimeout(confirmTimer.current);
      confirmTimer.current = setTimeout(() => setConfirmStop(false), STOP_CONFIRM_MS);
      return;
    }
    clearTimeout(confirmTimer.current);
    setConfirmStop(false);
    await saver?.flush();
    try {
      await call(ipc.meeting.meetingStop());
      // A stop that worked leaves no earlier failure on screen (cl-audit-MT3).
      setError(null);
      await loadLive();
    } catch (e) {
      logError("stop", e);
      setError(t("meetings.errors.stop"));
    }
  };

  const elapsed = live ? clock(now - Date.parse(live.started_at)) : null;
  const elapsedMs = live ? Math.max(0, now - Date.parse(live.started_at)) : 0;
  // The line shows what is known: it rests while the mic is lost, and never moves without a level.
  const micLost = micGaps.some((g) => g.back_ms === null);

  return (
    <main className="w-root notepad w-enter flex h-screen flex-col" data-area="meetings">
      {/* The yellow top: the time, big, and the ink line, with the meeting's two buttons. */}
      <div className={live ? "notepad__top" : undefined}>
      <header className="flex flex-wrap items-center justify-between gap-x-2 gap-y-1 px-4 pt-3 pb-2">
        <h1 className="notepad__title flex min-w-0 items-center gap-2 text-w-ink">
          {live && <StatusDot hue="live" live />}
          {t("meetings.notepad.title")}
          {elapsed && (
            <span className="notepad__clock" data-testid="notepad-clock">
              <span className="sr-only">{t("meetings.notepad.elapsed")} </span>
              {elapsed}
            </span>
          )}
        </h1>
        {live && (
          <div className="ms-auto flex items-center gap-1">
            {/* The first Stop press asks for a second one, said aloud (cl-audit-MT4). */}
            <span role="status" className="sr-only">
              {confirmStop ? t("meetings.notepad.stopConfirmHint") : ""}
            </span>
            <Pulse pulsing={justFlagged} hue="amber">
              <Button
                size="sm"
                icon={<Flag aria-hidden />}
                onClick={() => void flag()}
                title={t("meetings.notepad.flagHint")}
                aria-keyshortcuts="Control+Enter"
              >
                {t("meetings.notepad.flag")}
                <span aria-hidden className="ms-1 max-[440px]:hidden">
                  <Kbd keys="Ctrl+Enter" />
                </span>
              </Button>
            </Pulse>
            <Button
              size="sm"
              variant={confirmStop ? "danger" : "primary"}
              icon={<Square aria-hidden />}
              onClick={() => void stop()}
            >
              {confirmStop ? t("meetings.notepad.stopConfirm") : t("meetings.notepad.stop")}
            </Button>
          </div>
        )}
      </header>

      {live && (
        <div className="px-5 pt-2">
          <Line
            state={levels.length ? "listening" : micLost ? "paused" : "idle"}
            values={levels.length ? levels : undefined}
            height={32}
            label=""
            ticks={elapsedMs > 0 ? flags.map((at) => Math.min(1, at / elapsedMs)) : []}
          />
          <RunsOn feature="speech" />
        </div>
      )}
      </div>

      {error && (
        <div className="px-4 pt-3">
          <Notice tone="danger">{error}</Notice>
        </div>
      )}

      {live && capture && (
        <div className="flex flex-col gap-2 px-4 pt-3">
          <CaptureNotices
            capture={capture.source}
            app={capture.app}
            echoCancelled={capture.echoCancelled}
            mic={capture.mic}
            micName={capture.micName}
            micFallback={capture.micFallback}
            callSilent={callSilent}
            micGaps={micGaps}
            micBlocked={capture.micBlocked}
            micSilent={micSilent}
            live
          />
          {notesModel?.state === "Loading" && (
            <p className="w-hint" role="status" data-testid="notes-model">
              {t("meetings.notepad.notesModelLoading")}
            </p>
          )}
          {notesModel?.state === "Failed" && <Notice tone="warning">{t("meetings.notepad.notesModelFailed")}</Notice>}
        </div>
      )}

      {loadError ? (
        <div className="px-4 pt-3">
          <Notice
            tone="danger"
            action={
              <Button size="sm" onClick={() => void loadLive()}>
                {t("meetings.retry")}
              </Button>
            }
          >
            {loadError}
          </Notice>
        </div>
      ) : live === undefined ? (
        <p className="w-hint p-5" role="status">
          {t("meetings.notepad.loading")}
        </p>
      ) : live === null ? (
        <EmptyState className="m-auto px-6" mark={<NotebookPen />} title={t("meetings.notepad.notLive")} />
      ) : (
        <>
          <textarea
            aria-label={t("meetings.notepad.title")}
            placeholder={t("meetings.notepad.placeholder")}
            value={notes}
            disabled={!saver}
            onChange={(e) => {
              setNotes(e.target.value);
              saver?.update(e.target.value);
            }}
            onKeyDown={(e) => {
              if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
                e.preventDefault();
                void flag();
              }
            }}
            className="notepad__notes flex-1 resize-none px-4 py-3 text-w-ink outline-none placeholder:text-w-ink-faint focus-visible:shadow-none"
          />
          <footer className="flex min-h-10 items-center justify-between gap-2 border-t border-w-edge px-4 py-1.5">
            <ul className="notepad__flags flex min-w-0 flex-wrap gap-1" aria-live="polite">
              {flags.map((at, i) => (
                <li key={`${at}-${i}`}>
                  <Chip hue="neutral">{t("meetings.notepad.flagged", { time: clock(at) })}</Chip>
                </li>
              ))}
            </ul>
            <span role="status" className="w-hint shrink-0" data-state={saveState ?? undefined}>
              {saveState && t(`meetings.notepad.${saveState}`)}
            </span>
          </footer>
        </>
      )}
    </main>
  );
};
