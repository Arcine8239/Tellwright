import { useCallback, useEffect, useId, useRef, useState, type CSSProperties } from "react";
import { useTranslation } from "react-i18next";
import { ChevronDown, Flag, RotateCw, Trash2 } from "lucide-react";
import { commands, type MeetingDetail, type MeetingEvent, type MeetingStatus, type Result, type SpeakerRow } from "@/bindings";
import { listen } from "@tauri-apps/api/event";
import { ipc } from "@/ipc";
import { Button, Skeleton, Swash, TextArea } from "@/design/primitives";
import { Dialog } from "@/components/ui/Dialog";
import { call, logError, message, useMeetingEvents } from "./api";
import { InlineEdit } from "./InlineEdit";
import { clock, flagSpan, notesSaver, transcriptLines, withFlagMarks, type SaveState } from "./model";
import { SummaryMarkdown } from "./SummaryMarkdown";
import { summaryParts } from "./summarySections";
import { TaskCard } from "./TaskCard";
import { writeTicks } from "./ticks";
import { Timeline } from "./Timeline";
import { useLastLine } from "./useLastLine";
import { RanOn, RunsOn } from "./RunsOn";
import { timelineSpans } from "./timelineSpans";
import { failureOf } from "./MeetingMeta";
import { MeetingLede } from "./MeetingLede";
import { CaptureNotices } from "./CaptureNotices";
import { Notice } from "./Notice";
import "./meetings.css";

type Tab = "summary" | "transcript" | "notes";

const TABS: Tab[] = ["summary", "transcript", "notes"];

// Each speaker keeps one voice hue across the meeting, in the design's voice order (tokens `HUES`,
// which the time line and the list's lines draw from too). Orange is never a voice: it means live.
// Full class strings, so Tailwind sees them.
const SPEAKER_INK = ["text-w-cobalt-ink", "text-w-foam-ink", "text-w-lilac-ink", "text-w-amber-ink", "text-w-aqua-ink", "text-w-ink"];
const SPEAKER_DOT = ["bg-w-cobalt", "bg-w-foam", "bg-w-lilac", "bg-w-amber", "bg-w-aqua", "bg-w-ink"];
/** VC L29: the key of what a screen reader hears when a meeting's status goes from `before` (null: the
 *  meeting was just opened) to `now`, or null for nothing. A meeting opened while it records says so;
 *  any other meeting opened says nothing. */
const announcement = (before: MeetingStatus | null, now: MeetingStatus): string | null => {
  if (now === "recording") return before === "recording" ? null : "meetings.announce.recording";
  if (before === null || before === now) return null;
  if (now === "ready") return "meetings.announce.ready";
  if (now === "failed") return "meetings.announce.failed";
  if (before === "recording") return "meetings.announce.stopped";
  return null;
};

const hueIndex = (speakers: SpeakerRow[], label: string | null) => {
  const i = speakers.findIndex((s) => s.label === label);
  return i < 0 ? -1 : i % SPEAKER_INK.length;
};

interface MeetingViewProps {
  id: number;
  /** Tells the list to reload after a rename. */
  onChanged: () => void;
  /** The meeting was deleted: back to the list, with `note` to show there (vc-hunt-H5). */
  onDeleted: (note: string) => void;
}

export const MeetingView = ({ id, onChanged, onDeleted }: MeetingViewProps) => {
  const { t, i18n } = useTranslation();
  const [detail, setDetail] = useState<MeetingDetail | null>(null);
  const [error, setError] = useState<string | null>(null);
  // What the last action (a rename, a summary retry) said went wrong. Apart from `error`, which is
  // the read's and owns the Retry button (t7-vf-42).
  const [actionError, setActionError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  // The core said this meeting's call audio is silent under the user's speech (VB M1).
  const [callSilent, setCallSilent] = useState(false);
  // The core stopped this meeting because its audio couldn't be written: the error's kind (vc-hunt-M4).
  const [recordingFailed, setRecordingFailed] = useState<string | null>(null);
  const [tab, setTab] = useState<Tab>("summary");
  // Where the picked tab's pill slides in from: the last tab's place and width, seen from the new one.
  const [pillFrom, setPillFrom] = useState<CSSProperties>();
  const pick = (next: Tab) => {
    const [a, b] = [tab, next].map((name) => document.getElementById(`tab-${name}`)?.getBoundingClientRect());
    if (a && b?.width)
      setPillFrom({ "--from-x": `${a.left - b.left}px`, "--from-y": `${a.top - b.top}px`, "--from-w": a.width / b.width } as CSSProperties);
    setTab(next);
  };
  // Where the timeline asked the transcript to be read from.
  const [seek, setSeek] = useState<number | null>(null);
  // When the shown detail was asked for: its notes are final only if that was after the grace.
  const [readAt, setReadAt] = useState(0);
  // Reads in a row that failed: the next post-grace read waits a little longer (t7-vf-35).
  const [failedReads, setFailedReads] = useState(0);
  const asked = useRef(0); // the newest read asked for
  const shownRead = useRef(0); // the newest read shown
  const failedRead = useRef(0); // the newest read that failed
  // vc-hunt-H5 (ruling d171): Delete asks first, with Cancel focused, the default.
  const [asking, setAsking] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [deleteError, setDeleteError] = useState<string | null>(null);
  const cancelRef = useRef<HTMLButtonElement>(null);
  const deleteWhy = useId();
  const savedRead = useRef(0); // the newest read asked before a notes save landed (vc-hunt-H4)
  const shownId = useRef(id); // the meeting shown, for saves that land after a switch
  const [announce, setAnnounce] = useState(""); // what the live region says (VC L29)
  const spoken = useRef<{ id: number; status: MeetingStatus } | null>(null); // the status it last spoke for

  const load = useCallback(async () => {
    const at = Date.now();
    const n = ++asked.current;
    try {
      const d = await call(ipc.meeting.meetingGet(id));
      // An older read never replaces a newer one's detail; a newer read failing doesn't drop it (t7-vf-37).
      if (n < shownRead.current) return;
      shownRead.current = n;
      // A read asked before a notes save landed may hold the older notes: keep the saved ones (vc-hunt-H4).
      setDetail((prev) => (n <= savedRead.current && prev?.meeting.id === id ? { ...d, notes: prev.notes } : d));
      setReadAt(at);
      // A newer read already failed: older data doesn't clear its error or Retry (t7-vf-41).
      if (n < failedRead.current) return;
      setFailedReads(0);
      setError(null);
    } catch (e) {
      logError("open", e);
      // Only the newest read's failure is news: an older one failing late doesn't cover newer data.
      if (n !== asked.current) return;
      failedRead.current = n;
      setFailedReads((f) => f + 1);
      setError(t("meetings.errors.openMeeting"));
    }
  }, [id, t]);

  useEffect(() => {
    if (asking) cancelRef.current?.focus();
  }, [asking]);

  useEffect(() => {
    setDetail(null);
    setNotice(null);
    setActionError(null);
    setCallSilent(false);
    setRecordingFailed(null);
    setTab("summary");
    setPillFrom(undefined);
    setFailedReads(0);
    setAnnounce("");
    shownRead.current = asked.current;
    shownId.current = id;
    void load();
  }, [load, id]);

  // The Notes tab mounts only while shown, from detail.notes, and a save sends no event: the page
  // keeps what was saved, so coming back to the tab never starts from (and saves) older text (vc-hunt-H4).
  const notesSaved = useCallback(
    (text: string) => {
      if (shownId.current !== id) return;
      savedRead.current = asked.current;
      setDetail((d) => (d && d.meeting.id === id ? { ...d, notes: text } : d));
    },
    [id],
  );

  // VC L29: one live region stays mounted while the meeting's status changes, and says when the
  // recording starts and stops and when the summary is ready or failed.
  const liveStatus = detail?.meeting.id === id ? detail.meeting.status : null;
  useEffect(() => {
    if (liveStatus === null) return;
    const before = spoken.current?.id === id ? spoken.current.status : null;
    spoken.current = { id, status: liveStatus };
    if (before === liveStatus) return;
    const key = announcement(before, liveStatus);
    setAnnounce(key ? t(key) : "");
  }, [id, liveStatus, t]);

  useMeetingEvents(
    useCallback(
      (e: MeetingEvent) => {
        // A flag only ever lands on the live meeting; reload if that's the one shown.
        if (e.type === "Flagged") {
          if (detail?.meeting.status === "recording") void load();
        } else if (e.type === "CallSilent") {
          if (e.id === id) setCallSilent(true);
        } else if (e.type === "RecordingFailed") {
          if (e.id === id) {
            setRecordingFailed(e.reason);
            void load();
          }
        } else if (e.type !== "Error" && e.type !== "NotesModel" && "id" in e && e.id === id) void load();
      },
      [id, load, detail?.meeting.status],
    ),
  );

  // The notepad may save this meeting's last words for the grace after the stop, and the core says
  // nothing when it does: whichever tab is open, read the meeting again once the grace is over
  // (t7-vf-10c). Until a read asked for after it has come back, the notes stay read-only (t7-vf-31).
  // A read that failed is tried again, a little later each time (t7-vf-35); a read stamped before the
  // grace ended (the clock stepped back) re-arms too, since readAt is a dependency (t7-vf-36).
  const ended = Date.parse(detail?.meeting.ended_at ?? "");
  // An ended_at that can't be read has no grace to wait for (t7-vf-39).
  const graceEnds = Number.isFinite(ended) ? ended + NOTES_GRACE_MS : 0;
  const notesFinal = readAt >= graceEnds;
  const shown = detail !== null;
  useEffect(() => {
    if (!shown || notesFinal) return;
    // A read that keeps failing is left to the Try again button after a few tries (t7-vf-43).
    if (failedReads >= MAX_AUTO_READS) return;
    const backoff = failedReads ? Math.min(2_000 * 2 ** (failedReads - 1), 30_000) : 0;
    const timer = setTimeout(() => void load(), Math.max(backoff, graceEnds - Date.now()));
    return () => clearTimeout(timer);
  }, [shown, notesFinal, graceEnds, readAt, failedReads, load]);

  // Errors show in the view; rethrowing keeps the inline editor open with the draft.
  const act = async (run: () => Promise<unknown>, failed: string, done?: string) => {
    setActionError(null);
    try {
      await run();
      setNotice(done ?? null);
      await load();
      onChanged();
    } catch (e) {
      logError(failed, e);
      setActionError(t(`meetings.errors.${failed}`));
      throw e;
    }
  };

  useEffect(() => {
    if (seek === null || tab !== "transcript") return;
    const said = Array.from(document.querySelectorAll<HTMLElement>(".meeting-line[data-at]"));
    const line = said.reduce<HTMLElement | undefined>((found, el) => (Number(el.dataset.at) <= seek ? el : found), said[0]);
    line?.scrollIntoView({ block: "center" });
    line?.focus({ preventScroll: true });
    setSeek(null);
  }, [seek, tab]);

  const titleRef = useLastLine(detail?.meeting.title || t("meetings.untitled"));

  if (!detail) {
    return error ? (
      <Notice
        tone="danger"
        action={
          <Button size="sm" onClick={() => void load()}>
            {t("meetings.retry")}
          </Button>
        }
      >
        {error}
      </Notice>
    ) : (
      <div className="flex flex-col gap-3" role="status" aria-label={t("meetings.loadingMeeting")}>
        <Skeleton width="45%" height={28} />
        <Skeleton width="30%" />
        <Skeleton height={120} />
      </div>
    );
  }

  const status = detail.meeting.status;
  const title = detail.meeting.title || t("meetings.untitled");
  const lines = transcriptLines(detail);
  const flagged = detail.flags.map(flagSpan);
  const isFlagged = (at: number | null) => at !== null && flagged.some((f) => at >= f.important[0] && at <= f.important[1]);
  const lengthMs = detail.meeting.ended_at ? Date.parse(detail.meeting.ended_at) - Date.parse(detail.meeting.started_at) : 0;
  const voices = timelineSpans(detail.segments ?? [], detail.speakers, lengthMs, lengthMs / 200);
  // d170: until when the audio is kept for a retry, as a date.
  const keptAt = detail.audio_kept_until ? new Date(detail.audio_kept_until) : null;
  const keptUntil =
    keptAt &&
    (Number.isNaN(keptAt.getTime())
      ? detail.audio_kept_until
      : new Intl.DateTimeFormat(i18n.language, { dateStyle: "medium" }).format(keptAt));
  const rename = (label: string) => (name: string) =>
    act(() => call(ipc.meeting.meetingSpeakerRename(id, label, name)), "rename", t("meetings.renamed", { name }));
  // The core refuses a meeting that records, or whose summary runs or waits; the page says why first.
  const deleteBlocked =
    status === "recording"
      ? t("meetings.delete.recording")
      : status === "processing" || status === "waiting"
        ? t("meetings.delete.summaryRunning")
        : null;
  const askDelete = () => {
    setDeleteError(null);
    setAsking(true);
  };
  const remove = async () => {
    setDeleting(true);
    try {
      // What became of the notes when they didn't go to the Recycle Bin (d183, d189).
      const left = await call(ipc.meeting.meetingDelete(id));
      setAsking(false);
      writeTicks(id, new Set());
      onDeleted(
        !left
          ? t("meetings.delete.done")
          : left.type === "DeletedForGood"
            ? t("meetings.delete.notesDeletedForGood")
            : t(left.type === "BinOff" ? "meetings.delete.notesKeptBinOff" : "meetings.delete.notesKept", {
                path: left.path,
                interpolation: { escapeValue: false },
              }),
      );
    } catch (e) {
      logError("delete", e);
      setAsking(false);
      // The core's message names the file that couldn't be deleted; the meeting is kept.
      setDeleteError(t("meetings.errors.delete", { error: message(e), interpolation: { escapeValue: false } }));
      // Some of its files may be gone already: show what is left.
      void load();
    } finally {
      setDeleting(false);
    }
  };

  return (
    <article className="meeting-page flex min-w-0 flex-col" aria-labelledby="meeting-title">
      <p role="status" aria-atomic="true" className="sr-only" data-testid="meeting-announce">
        {announce}
      </p>
      <header className="meeting-head">
        <div className="meeting-head__title">
          <h1 id="meeting-title" ref={titleRef} className="meeting-title">
            <InlineEdit
              value={title}
              hint={t("meetings.renameTitle")}
              inputLabel={t("meetings.renameTitle")}
              onSave={(next) => act(() => call(ipc.meeting.meetingRename(id, next)), "rename")}
              className="w-full"
            />
            <Swash shape={1} />
          </h1>
          {/* Escape closes it; the dialog the button opens takes the focus itself. */}
          <details
            className="meeting-more"
            onKeyDown={(e) => {
              if (e.key !== "Escape" || !e.currentTarget.open) return;
              e.currentTarget.open = false;
              e.currentTarget.querySelector("summary")?.focus();
            }}
            onBlur={(e) => {
              if (!e.currentTarget.contains(e.relatedTarget as Node | null)) e.currentTarget.open = false;
            }}
          >
            <summary className="w-btn w-btn--secondary">
              {t("meetings.more")}
              <ChevronDown aria-hidden />
            </summary>
            <div className="meeting-more__panel">
              <Button
                variant="ghost"
                size="sm"
                icon={<Trash2 aria-hidden />}
                disabled={deleteBlocked !== null}
                aria-describedby={deleteBlocked !== null ? deleteWhy : undefined}
                onClick={askDelete}
              >
                {t("meetings.delete.button")}
              </Button>
              {deleteBlocked !== null && (
                <span id={deleteWhy} className="w-hint">
                  {deleteBlocked}
                </span>
              )}
            </div>
          </details>
        </div>
        <div className="meeting-head__line">
          <MeetingLede row={detail.meeting} speakers={detail.speakers} flags={detail.flags.length} />
        </div>
      </header>

      <CaptureNotices
        capture={detail.capture}
        app={detail.capture_app}
        echoCancelled={detail.echo_cancelled}
        mic={detail.mic_recorded}
        micName={detail.mic_name}
        micFallback={detail.mic_fallback}
        callSilent={(callSilent || detail.call_silent) && status === "recording"}
        micGaps={detail.mic_gaps}
        micBlocked={detail.mic_blocked}
        micSilent={detail.mic_silent}
        live={status === "recording"}
        show={status === "recording" ? "all" : "rest"}
      />
      {recordingFailed && <Notice tone="danger">{t("meetings.capture.recordingFailed", { reason: recordingFailed })}</Notice>}

      {error && (
        <Notice
          tone="danger"
          action={
            failedReads > 0 ? (
              <Button size="sm" onClick={() => void load()}>
                {t("meetings.retry")}
              </Button>
            ) : undefined
          }
        >
          {error}
        </Notice>
      )}
      {actionError && <Notice tone="danger">{actionError}</Notice>}
      {notice && <Notice tone="success">{notice}</Notice>}
      {deleteError && <Notice tone="danger">{deleteError}</Notice>}

      <Dialog
        open={asking}
        onOpenChange={(open) => {
          if (!open && !deleting) setAsking(false);
        }}
        title={t("meetings.delete.title", { title, interpolation: { escapeValue: false } })}
        closeLabel={t("meetings.delete.cancel")}
        dismissible={!deleting}
        initialFocusRef={cancelRef}
        contentFades={false}
        footer={
          <>
            <Button ref={cancelRef} disabled={deleting} onClick={() => setAsking(false)}>
              {t("meetings.delete.cancel")}
            </Button>
            <Button variant="danger" loading={deleting} onClick={() => void remove()}>
              {deleting ? t("meetings.delete.deleting") : t("meetings.delete.confirm")}
            </Button>
          </>
        }
      >
        <div className="flex flex-col gap-2 text-w-body">
          <p>{t("meetings.delete.gone")}</p>
          <p>{t("meetings.delete.recycled")}</p>
          <p className="text-w-ink-soft">{t("meetings.delete.kept")}</p>
        </div>
      </Dialog>

      <div>
        <div role="tablist" aria-label={title} className="w-tabs meeting-seg">
          {TABS.map((name) => (
            <button
              key={name}
              id={`tab-${name}`}
              role="tab"
              type="button"
              aria-selected={tab === name}
              aria-controls={tab === name ? `panel-${name}` : undefined}
              tabIndex={tab === name ? 0 : -1}
              onClick={() => pick(name)}
              onKeyDown={(e) => {
                const step = e.key === "ArrowRight" ? 1 : e.key === "ArrowLeft" ? -1 : 0;
                if (!step) return;
                const next = TABS[(TABS.indexOf(name) + step + TABS.length) % TABS.length];
                pick(next);
                document.getElementById(`tab-${next}`)?.focus();
              }}
              className="w-tab"
            >
              {tab === name && <span aria-hidden className="meeting-seg__pill" style={pillFrom} />}
              <span className="meeting-seg__label">{t(`meetings.tabs.${name}`)}</span>
            </button>
          ))}
        </div>

        <div id={`panel-${tab}`} role="tabpanel" aria-labelledby={`tab-${tab}`} className="w-glide-in meeting-panel" key={tab}>
          {tab === "summary" && (
            <Summary
              meeting={id}
              onTicked={() => void load()}
              status={status}
              markdown={detail.summary}
              notes={detail.notes}
              failure={failureOf(detail.meeting)}
              onRetry={() => act(() => call(ipc.meeting.meetingSummaryRetry(id)), "retry")}
            />
          )}

          {tab === "transcript" && (
            <div className="meeting-said">
              {voices.length > 0 ? (
                <Timeline
                  spans={voices}
                  flags={detail.flags}
                  lengthMs={lengthMs}
                  names={detail.speakers.map((s) => s.name)}
                  onSeek={(ms) => {
                    setTab("transcript");
                    setSeek(ms);
                  }}
                />
              ) : lengthMs > 0 && detail.flags.length > 0 && (
                <div className="meeting-timeline" aria-hidden>
                  {flagged.map((f, i) => (
                    <span
                      key={i}
                      className="meeting-timeline__flag"
                      style={{
                        left: `${Math.min(100, (f.important[0] / lengthMs) * 100)}%`,
                        width: `${Math.min(100 - Math.min(100, (f.important[0] / lengthMs) * 100), ((f.important[1] - f.important[0]) / lengthMs) * 100)}%`,
                      }}
                    />
                  ))}
                </div>
              )}
              {detail.speakers.length > 0 && (
                <section aria-labelledby="people-heading">
                  <h3 id="people-heading" className="sr-only">
                    {t("meetings.people")}
                  </h3>
                  <ul className="flex flex-wrap gap-x-4 gap-y-1">
                    {detail.speakers.map((s, i) => (
                      <li key={s.label} className="inline-flex items-center gap-1.5 text-w-small">
                        <span aria-hidden className={`h-2 w-2 rounded-full ${SPEAKER_DOT[i % SPEAKER_DOT.length]}`} />
                        <InlineEdit
                          value={s.name}
                          label={t("meetings.renameSpeaker", { name: s.name })}
                          inputLabel={t("meetings.renameInput")}
                          onSave={rename(s.label)}
                        />
                      </li>
                    ))}
                  </ul>
                </section>
              )}
              {lines.length ? (
                <ol className="flex max-w-[76ch] flex-col">
                  {withFlagMarks(lines, detail.flags).map((item) => {
                    if (item.kind === "flag") {
                      // M3: the press itself, small and quiet; the lines it covers keep their wash.
                      return (
                        <li
                          key={`flag-${item.at_ms}`}
                          data-testid="flag-mark"
                          className="meeting-flagmark grid grid-cols-[60px_1fr] gap-x-3 px-2 py-0.5"
                        >
                          <span className="pt-0.5 text-w-amber-ink">
                            <Flag aria-hidden className="inline h-3 w-3" />
                          </span>
                          <span className="text-w-small text-w-ink-soft">{t("meetings.flagMark", { time: clock(item.at_ms) })}</span>
                        </li>
                      );
                    }
                    const { line: l, i } = item;
                    const hue = hueIndex(detail.speakers, l.label);
                    const flaggedLine = isFlagged(l.at_ms);
                    return (
                      <li
                        key={i}
                        data-flagged={flaggedLine || undefined}
                        className="meeting-line grid grid-cols-[60px_1fr] gap-x-3 rounded-w-sm px-2 py-1.5"
                        data-at={l.at_ms ?? undefined}
                        tabIndex={-1}
                      >
                        <span className="meeting-line__time w-mono pt-0.5 text-w-small text-w-ink-faint">
                          {l.at_ms !== null && clock(l.at_ms)}
                          {flaggedLine && <Flag aria-hidden className="ms-1 inline h-3 w-3 text-w-amber-ink" />}
                          {/* vc-hunt-L30: the icon is hidden, so the line says it is flagged in words. */}
                          {flaggedLine && <span className="sr-only">{t("meetings.flaggedLine")}</span>}
                        </span>
                        <p className="text-w-body leading-relaxed">
                          {l.name &&
                            (l.label ? (
                              <InlineEdit
                                value={l.name}
                                label={t("meetings.renameSpeaker", { name: l.name })}
                                inputLabel={t("meetings.renameInput")}
                                onSave={rename(l.label)}
                                className={`font-semibold ${hue >= 0 ? SPEAKER_INK[hue] : ""}`}
                              />
                            ) : (
                              <span className="font-semibold text-w-ink-soft">{l.name}</span>
                            ))}
                          {l.name && " "}
                          <span className="text-w-ink">{l.text}</span>
                        </p>
                      </li>
                    );
                  })}
                </ol>
              ) : (
                <p className="w-hint">{t("meetings.transcriptEmpty")}</p>
              )}
            </div>
          )}

          {tab === "notes" && (
            <Notes
              id={id}
              notes={detail.notes}
              onSaved={notesSaved}
              waiting={Boolean(detail.meeting.ended_at) && !notesFinal && failedReads < MAX_AUTO_READS}
              editable={
                notesFinal && (status === "ready" || status === "failed" || status === "unfinished" || status === "waiting")
              }
            />
          )}
        </div>
      </div>
      {(keptUntil || status !== "recording") && (
        <footer className="meeting-foot">
          {status !== "recording" && (
            <CaptureNotices
              capture={detail.capture}
              app={detail.capture_app}
              echoCancelled={detail.echo_cancelled}
              mic={detail.mic_recorded}
              micName={detail.mic_name}
              micFallback={detail.mic_fallback}
              callSilent={false}
              live={false}
              show="source"
            />
          )}
          {status !== "recording" && detail.transcript && <RanOn what="transcript" where={detail.transcript_ran_on} />}
          {status !== "recording" && detail.summary && <RanOn what="summary" where={detail.summary_ran_on} />}
          {keptUntil && (
            <p data-testid="audio-kept" className="w-hint">
              {t("meetings.audioKeptUntil", { date: keptUntil })}
            </p>
          )}
        </footer>
      )}
    </article>
  );
};

const Summary = ({
  meeting,
  onTicked,
  status,
  markdown,
  notes,
  failure,
  onRetry,
}: {
  meeting: number;
  onTicked: () => void;
  status: MeetingStatus;
  markdown: string;
  /** The user's notes: their headings stay open in the summary. */
  notes: string;
  /** Why the summary failed, as the core stored it (vc-hunt-L1). */
  failure?: string | null;
  onRetry?: () => Promise<void>;
}) => {
  const { t } = useTranslation();
  if (markdown.trim()) {
    const { lead, more, tasks, body, moments, details } = summaryParts(markdown, notes);
    return (
      <div className="meeting-art">
        {lead && (
          <div className="meeting-summary meeting-lead">
            <SummaryMarkdown markdown={lead} />
          </div>
        )}
        {more && (
          <div className="meeting-summary">
            <SummaryMarkdown markdown={more} />
          </div>
        )}
        {body && (
          <div className="meeting-summary">
            <SummaryMarkdown markdown={body} />
          </div>
        )}
        {tasks.length > 0 && <TaskCard meeting={meeting} tasks={tasks} onWritten={onTicked} />}
        {moments && (
          <div className="meeting-summary">
            <SummaryMarkdown markdown={moments} />
          </div>
        )}
        {/* Closed until asked for; another meeting's starts closed too. */}
        {details && (
          <details key={meeting} className="meeting-details">
            <summary>{t("meetings.allDetails")}</summary>
            <div className="meeting-summary">
              <SummaryMarkdown markdown={details} />
            </div>
          </details>
        )}
      </div>
    );
  }
  const text = {
    recording: t("meetings.summaryRecording"),
    processing: t("meetings.summaryPending"),
    unfinished: t("meetings.summaryUnfinished"),
    waiting: t("meetings.summaryWaiting"),
    failed: t("meetings.summaryFailed"),
    ready: t("meetings.summaryEmpty"),
  }[status];
  // The core retries an interrupted meeting's summary as it does a failed one (vc-hunt-M2).
  if (status === "failed" || status === "unfinished") {
    return (
      <Notice
        tone={status === "failed" ? "danger" : "warning"}
        action={
          onRetry && (
            <Button size="sm" icon={<RotateCw aria-hidden />} onClick={() => void onRetry().catch(() => {})}>
              {status === "failed" ? t("meetings.retry") : t("meetings.finishSummary")}
            </Button>
          )
        }
      >
        {text}
        {/* vc-hunt-L1: the user sees why, not only that it failed. */}
        {failure && (
          <span data-testid="summary-failure" className="mt-0.5 block select-text break-words">
            {t("meetings.failureReason", { reason: failure })}
          </span>
        )}
        {/* Where a new summary would run, beside the button that asks for one. */}
        {onRetry && <RunsOn feature="summary" className="mt-0.5 block" />}
      </Notice>
    );
  }
  return (
    // Not a live region: the view's own region says what changed (VC L29).
    <div className="flex max-w-md flex-col gap-3">
      <p className="text-w-body text-w-ink-soft">{text}</p>
      {status === "processing" && (
        <div className="flex flex-col gap-2" aria-hidden>
          <Skeleton width="80%" />
          <Skeleton width="65%" />
          <Skeleton width="72%" />
        </div>
      )}
      {status === "waiting" && <TurnOnWorkMode />}
    </div>
  );
};

type WorkModeEvent = { state: "Off" | "Loading" | "On"; cause: string; error: string | null };

// runtime-2's `work_mode_set(on)`. Until it merges the button stays hidden and the text explains the
// tray and shortcuts instead.
const workModeSet = (commands as unknown as { workModeSet?: (on: boolean) => Promise<Result<null, string>> }).workModeSet;
const workModeGet = (commands as unknown as { workModeGet?: () => Promise<Result<boolean, string>> }).workModeGet;

/** The "Turn on work mode" button for a waiting summary. The result comes back as the `work-mode`
 *  event: Loading shows progress, On lets the core resume the summary (the view reloads on
 *  SummaryResumed), and a failed start shows why. Offered only while work mode is off: since
 *  vc-hunt-M29 a summary also waits its turn while work mode is on, one meeting at a time, and the
 *  button would offer a mode that's already on (vb-m29-L1). */
const TurnOnWorkMode = () => {
  const { t } = useTranslation();
  const [state, setState] = useState<"idle" | "loading" | "failed">("idle");
  // Whether work mode is on: null until work_mode_get answers or a work-mode event says.
  const [on, setOn] = useState<boolean | null>(null);

  useEffect(() => {
    let live = true;
    const off = listen<WorkModeEvent>("work-mode", ({ payload }) => {
      if (payload.state === "Loading") setState("loading");
      else if (payload.state === "On") {
        setOn(true);
        setState("idle");
      } else {
        setOn(false);
        if (payload.error) {
          // The core's own text is for the log, not the notice (t7-vf-28).
          logError("work mode", payload.error);
          setState("failed");
        } else setState("idle");
      }
    });
    // An event that lands first is newer than this read, so the read never overrides it.
    void workModeGet?.().then((r) => {
      if (live && r.status === "ok") setOn((seen) => seen ?? r.data);
    });
    return () => {
      live = false;
      void off.then((unlisten) => unlisten());
    };
  }, []);

  if (!workModeSet || on !== false) return null;
  const turnOn = async () => {
    setState("loading");
    const r = await workModeSet(true);
    if (r.status === "error") {
      logError("work mode on", r.error);
      setState("failed");
    }
  };
  return (
    <div className="flex flex-col items-start gap-2">
      <Button variant="primary" size="sm" loading={state === "loading"} onClick={() => void turnOn()}>
        {state === "loading" ? t("meetings.workMode.turningOn") : t("meetings.workMode.turnOn")}
      </Button>
      {state === "failed" && <Notice tone="danger">{t("meetings.workMode.failed")}</Notice>}
    </div>
  );
};

/** The core refuses note edits for NOTES_GRACE (10 s) after a stop, while the notepad may still save
 *  the meeting's last words; a second of slack on top. */
const NOTES_GRACE_MS = 11_000;
/** Reads that failed before the page stops trying again by itself (t7-vf-43). */
const MAX_AUTO_READS = 5;

/** Your notes. Editable once the call is over and its notes are final (MeetingView decides: during
 *  the call and its grace, the notepad owns them). Never saves text older than the core's (t7-vf-10b). */
export const Notes = ({
  id,
  notes,
  editable,
  waiting = false,
  onSaved,
}: {
  id: number;
  notes: string;
  editable: boolean;
  /** The meeting has ended and its notes will open for editing in a moment (t7-vf-33). */
  waiting?: boolean;
  /** Each save that landed, so the page keeps the saved notes for the tab's next mount (vc-hunt-H4). */
  onSaved?: (text: string) => void;
}) => {
  const { t } = useTranslation();
  const [text, setText] = useState(notes);
  const [state, setState] = useState<SaveState | null>(null);
  // The notes the field's text is based on. When the core's notes change (a reload), the field takes
  // them unless you've typed since. You can only type once the notes are final, and after that
  // nothing else writes them, so nothing newer is lost. Adjusted during render, so the field never
  // shows the old notes for even one frame (t7-vf-38).
  const [base, setBase] = useState(notes);
  // The field took the core's newer notes: a save still waiting from before holds older text, and
  // would write it back over them (t7-vf-32; typing back to the base text counts as not typed).
  const adopted = useRef(false);
  if (notes !== base) {
    setBase(notes);
    if (text === base) {
      setText(notes);
      adopted.current = true;
    }
  }
  // Waited for: the page says so while it does, and says when the notes open (t7-vf-33).
  const [waited, setWaited] = useState(false);
  if (waiting && !waited) setWaited(true);
  // Made in the effect, not memoized: a disposed saver never saves again, and StrictMode (or a
  // remount) runs the cleanup and then the effect again, which must get a fresh one.
  const saver = useRef<ReturnType<typeof notesSaver> | null>(null);
  useEffect(() => {
    const s = notesSaver(async (n) => {
      await call(ipc.meeting.meetingNotesSet(id, n));
      onSaved?.(n);
    }, setState);
    saver.current = s;
    // Leaving the tab sends what's pending at once, not after the debounce (vc-hunt-H4).
    return () => {
      if (saver.current === s) saver.current = null;
      void s.leave();
    };
  }, [id, onSaved]);
  useEffect(() => {
    if (!adopted.current) return;
    adopted.current = false;
    saver.current?.discard();
  });

  // One wrapper and one live region across reading, waiting and editing, so what happens is said
  // (saves and failures: t7-vf-21; the wait and the opening: t7-vf-33).
  const said = editable
    ? state
      ? t(`meetings.notepad.${state}`)
      : waited
        ? t("meetings.notesOpen")
        : ""
    : waiting
      ? t("meetings.notesOpening")
      : "";
  return (
    <div className="meeting-paper flex max-w-[68ch] flex-col gap-1.5">
      {editable ? (
        <TextArea
          label={t("meetings.tabs.notes")}
          value={text}
          rows={12}
          placeholder={t("meetings.notesEmpty")}
          onChange={(e) => {
            setText(e.target.value);
            saver.current?.update(e.target.value);
          }}
        />
      ) : notes.trim() ? (
        <div className="meeting-notes whitespace-pre-wrap text-w-body leading-relaxed">{notes}</div>
      ) : waiting ? null : (
        <p className="w-hint">{t("meetings.notesEmpty")}</p>
      )}
      {(editable || waiting || waited) && (
        <p role="status" className="w-hint min-h-[1.35em]" data-state={state ?? undefined}>
          {said}
        </p>
      )}
    </div>
  );
};
