import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { ArrowLeft, Circle, Settings2, Square } from "lucide-react";
import { ipc } from "@/ipc";
import { Banner, Button, PenTitle, Skeleton } from "@/design/primitives";
import { LiveNow } from "../meetings/LiveNow";
import { call, logError, useMeetings } from "../meetings/api";
import { coreErrorKey, registerMeetingsPage, takeParkedMeeting } from "../meetings/alerts";
import { MeetingList } from "../meetings/MeetingList";
import { EmptyDrawing } from "../meetings/EmptyDrawing";
import { RunsOn } from "../meetings/RunsOn";
import { MeetingSettings } from "../meetings/MeetingSettings";
import { MeetingView } from "../meetings/MeetingView";
import { Notice } from "../meetings/Notice";
import { recordDetected, useDetectedCall } from "../meetings/detectedCall";
import { isolate } from "@/overlay/callPrompt";

/** The Meetings tab: start and stop meeting notes, browse past meetings, and meeting settings. */
export const MeetingsRoute = () => {
  const { t } = useTranslation();
  const { rows, error, lastEvent, refresh } = useMeetings();
  // The meeting whose page is open; none is the list.
  const [selected, setSelected] = useState<number | null>(null);
  const back = useRef<HTMLButtonElement>(null);
  const startStopRef = useRef<HTMLButtonElement>(null);
  const [view, setView] = useState<"meetings" | "settings">("meetings");
  const [busy, setBusy] = useState<"start" | "stop" | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [deletedNotice, setDeletedNotice] = useState<string | null>(null);
  const [announce, setAnnounce] = useState(""); // what the page's live region says (vc-hunt-L29)

  const live = rows?.find((r) => r.status === "recording");
  const unfinished = rows?.some((r) => r.status === "unfinished");

  // vc-hunt-M3: while this page is mounted it shows meeting errors in place (MeetingAlerts, the app's
  // notice, stays quiet), and a notice's "Open the meeting" opens that meeting here: now, or on mount.
  useEffect(() => {
    const parked = takeParkedMeeting();
    if (parked !== null) setSelected(parked);
    return registerMeetingsPage((id) => {
      setSelected(id);
      setView("meetings");
    });
  }, []);

  // A meeting that leaves the list while its page is open (deleted elsewhere) gives the list back.
  // One just started isn't in the rows yet, so only a meeting that was there counts.
  const listed = useRef(new Set<number>());
  useEffect(() => {
    if (!rows) return;
    const before = listed.current;
    const now = new Set(rows.map((r) => r.id));
    listed.current = now;
    setSelected((open) => (open !== null && before.has(open) && !now.has(open) ? null : open));
  }, [rows]);

  useEffect(() => {
    if (lastEvent?.type === "Error") {
      logError("core", lastEvent.message);
      // Known causes keep their meaning; anything else gets the general message.
      setActionError(t(coreErrorKey(lastEvent.message)));
    }
  }, [lastEvent, t]);

  const focusOn = (selector: string) =>
    requestAnimationFrame(() => document.querySelector<HTMLElement>(selector)?.focus());

  const openMeeting = (id: number) => {
    setDeletedNotice(null);
    setSelected(id);
    requestAnimationFrame(() => back.current?.focus());
  };

  // Back to the list, with the keyboard on the meeting that was open.
  const toList = () => {
    const was = selected;
    setSelected(null);
    focusOn(`[data-meeting-id="${was}"]`);
  };

  // vc-hunt-H5: a deleted meeting leaves the list, its page gives way to the list, and the keyboard
  // lands on the newest meeting. `note` says where the notes went.
  const deleted = async (note: string) => {
    setActionError(null);
    setDeletedNotice(note);
    setSelected(null);
    await refresh();
    focusOn("[data-meeting-id]");
  };

  const toggle = async () => {
    const stopping = Boolean(live);
    setBusy(stopping ? "stop" : "start");
    setActionError(null);
    setDeletedNotice(null);
    setAnnounce("");
    const onScreen = view === "meetings" ? selected : null;
    try {
      const id = await call(stopping ? ipc.meeting.meetingStop() : ipc.meeting.meetingStart());
      setSelected(id);
      setView("meetings");
      await refresh();
      // The open meeting's view says its own stop; one that wasn't on screen would stop in silence.
      if (stopping && id !== onScreen) setAnnounce(t("meetings.announce.stopped"));
      requestAnimationFrame(() => {
        // The banner's button leaves with the list: the keyboard goes to the page's Stop.
        if (document.activeElement === document.body) (startStopRef.current ?? back.current)?.focus();
      });
    } catch (e) {
      logError(stopping ? "stop" : "start", e);
      setActionError(t(stopping ? "meetings.errors.stop" : "meetings.errors.start"));
    } finally {
      setBusy(null);
    }
  };

  // d264 zoom-5: a call the core detected is a target here too, for the keyboard (the card takes no focus).
  const detected = useDetectedCall(!live && rows !== null);
  const recordCall = async () => {
    if (!detected) return;
    setBusy("start");
    setActionError(null);
    setDeletedNotice(null);
    try {
      const id = await recordDetected(detected.id);
      setSelected(id);
      setView("meetings");
      await refresh();
    } catch (e) {
      logError("record call", e);
      setActionError(t("meetings.errors.start"));
    } finally {
      setBusy(null);
    }
  };

  const page = view === "settings" ? "settings" : selected === null ? "list" : "meeting";
  // The running meeting is the one on screen: its banner holds the one Stop.
  const liveOpen = page === "meeting" && live?.id === selected;

  const startStop = (
    <Button
      ref={startStopRef}
      variant={(page === "list" && detected && !live) || (page !== "list" && live && !liveOpen) ? "secondary" : "primary"}
      onClick={toggle}
      loading={busy !== null}
      disabled={rows === null}
      icon={live ? <Square aria-hidden /> : <Circle aria-hidden className="fill-current" />}
    >
      {busy === "start" ? t("meetings.starting") : busy === "stop" ? t("meetings.stopping") : live ? t("meetings.stop") : t("meetings.start")}
    </Button>
  );

  const record = detected && !live && (
    <Button
      variant={page === "list" ? "primary" : "secondary"}
      onClick={recordCall}
      disabled={busy !== null}
      data-testid="record-detected-call"
    >
      {t("meetings.calls.recordDetected", { app: isolate(detected.display) })}
    </Button>
  );

  return (
    <div data-testid="route-meetings" data-w-root data-area="meetings" data-page={page} className="meetings-root">
      <p role="status" className="sr-only" data-testid="meetings-announce">
        {announce}
      </p>
      <header className="w-page__head meetings-head">
        <div className="min-w-0">
          {page === "meeting" ? (
            <>
              {/* Focus lands here on opening: the button's description says which meeting this is. */}
              <Button
                ref={back}
                variant="secondary"
                icon={<ArrowLeft aria-hidden />}
                onClick={toList}
                aria-describedby="meeting-opened"
              >
                {t("meetings.backToMeetings")}
              </Button>
              <span id="meeting-opened" className="sr-only">
                {rows?.find((r) => r.id === selected)?.title}
              </span>
            </>
          ) : (
            <>
              <h1 className="w-title meetings-title">
                <PenTitle>{page === "settings" ? t("meetings.settingsTitle") : t("meetings.title")}</PenTitle>
              </h1>
            </>
          )}
        </div>
        <div className="w-page__actions meetings-head__actions">
          {page === "settings" && (
            <Button variant="ghost" icon={<ArrowLeft aria-hidden />} onClick={() => setView("meetings")}>
              {t("meetings.backToMeetings")}
            </Button>
          )}
          {page !== "list" && record}
          {/* The page's own settings, by name: an icon alone didn't say whose. */}
          {page === "list" && (
            <Button
              variant="ghost"
              icon={<Settings2 aria-hidden />}
              onClick={() => setView("settings")}
            >
              {t("meetings.settingsTitle")}
            </Button>
          )}
          {/* A past meeting's page has no Start (that is the list's button); Stop is wherever you are.
              Kept while it works, so the keyboard stays on it from Start to Stop. */}
          {page !== "list" && !liveOpen && (page !== "meeting" || live || busy !== null) && startStop}
        </div>
      </header>

      {page === "list" && (
        <Banner className="meetings-now" title={live ? live.title || t("meetings.untitled") : t("meetings.lede")}>
          {live && (
            <>
              <p>{t("meetings.live")}</p>
              <LiveNow id={live.id} since={live.started_at} />
            </>
          )}
          <div className="meetings-now__actions">
            {record}
            {startStop}
          </div>
        </Banner>
      )}

      {liveOpen && live && (
        <Banner className="meetings-now" title={t("meetings.live")}>
          <LiveNow id={live.id} since={live.started_at} />
          <div className="meetings-now__actions">{startStop}</div>
        </Banner>
      )}

      {page === "list" && (
        <p className="meetings-runs empty:hidden">
          <RunsOn feature="speech" />
          <RunsOn feature="summary" />
        </p>
      )}

      {actionError && <Notice tone="danger">{actionError}</Notice>}
      {deletedNotice && <Notice tone="success">{deletedNotice}</Notice>}
      {error && (
        <Notice
          tone="danger"
          action={
            <Button size="sm" onClick={() => void refresh()}>
              {t("meetings.retry")}
            </Button>
          }
        >
          {t("meetings.loadError")}
        </Notice>
      )}
      {unfinished && <Notice tone="warning">{t("meetings.unfinished")}</Notice>}

      {page === "settings" ? (
        <MeetingSettings />
      ) : selected !== null ? (
        <MeetingView key={selected} id={selected} onChanged={() => void refresh()} onDeleted={(note) => void deleted(note)} />
      ) : rows?.length === 0 ? (
        // EmptyState's classes with a real heading, so the empty page keeps its outline (t7-vf-20).
        <section className="w-empty" aria-labelledby="meetings-empty">
          <EmptyDrawing />
          <h2 id="meetings-empty" className="w-empty__title">
            {t("meetings.empty.title")}
          </h2>
          <p className="w-empty__body">
            {t("meetings.empty.body")}
          </p>
        </section>
      ) : rows ? (
        <MeetingList rows={rows} onOpen={openMeeting} />
      ) : error ? null : (
        <div className="flex max-w-xs flex-col gap-2" role="status" aria-label={t("meetings.loadingList")}>
          <Skeleton height={44} />
          <Skeleton height={44} />
          <Skeleton height={44} />
        </div>
      )}
    </div>
  );
};
