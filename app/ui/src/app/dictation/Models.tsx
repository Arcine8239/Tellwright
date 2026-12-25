import { useElsewhere } from "./elsewhere";
import { notHere, useAiConfig, type NotHere } from "@/components/settings/ai/place";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { commands } from "@/bindings";
import { Button, Progress, Segmented, Spinner, StatusDot, Switch } from "@/design/primitives";
import { NotesFolder } from "./NotesFolder";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { isMissingCommand } from "./optional";
import { openSection } from "@/app/sectionNav";
import { errorText, unwrap, useLoad, type Load } from "./useLoad";
import { readModelsInfo, type Presence } from "@/components/firstrun/optionalCommands";
import { PenTitle } from "./PenTitle";

// runtime-2's work_mode_get/set, work_mode_idle_get/set and models_info (vf-45), called by name
// until its bindings merge; a "command not found" reply hides that part of the page, so nothing
// here shows a number the core didn't measure. shortcut: switch to commands.* once merged.
type IdleChoice = "15" | "30" | "60" | "never";
interface ModelsInfo {
  /** False when the model's files aren't in the models folder. */
  speech_present: boolean;
  /** Null: Writing runs elsewhere, so no writing model is needed here. */
  writer_present: boolean | null;
  speech_loaded: boolean;
  writer_loaded: boolean;
  /** From recorded.toml: the text model's context window, in tokens (null: not recorded yet). */
  ctx_size: number | null;
  /** From recorded.toml: what the text model needs loaded, in bytes. */
  need_bytes: number | null;
  /** Measured now: what Whisper is using, and its budget, in bytes (null: not measured). */
  used_bytes: number | null;
  budget_bytes: number | null;
  /** The models folder the core uses (models_dir(): WHISPER_MODELS or the default); never hard-coded (vf-45b). */
  models_dir?: string | null;
  /** t6 Task 16: the text model per role; null when recorded.toml can't be
   *  read; absent from a core without the wiring, which keeps the single writing model row. */
  dictation_model?: TextModelInfo | null;
  meeting_model?: TextModelInfo | null;
  /** d165: the accuracy model's files are in place (null: the final pass is off); read through readModelsInfo. */
  final_pass_present?: boolean | null;
  /** d165: meeting transcription's model (Parakeet with Silero); read through readModelsInfo. */
  meeting_speech_present?: boolean;
}
/** Serde internally tagged on "state"; Failed's reason is user-facing text. */
type TextModelState =
  | { state: "Unloaded" }
  | { state: "Loading" }
  | { state: "Ready" }
  | { state: "Failed"; reason: string };
interface TextModelInfo {
  /** The file recorded.toml names for the role. */
  model: string;
  /** The file is in the models folder; null: its work runs elsewhere. */
  present: boolean | null;
  ctx_size: number;
  need_bytes: number;
  /** Both roles name the same file, so one server serves both. */
  shared: boolean;
  status: TextModelState;
}
/** How often the page re-reads models_info while a model loads (the dictation model has no event). */
const LOADING_REREAD_MS = 2000;
/** After this many fast reads a load that hasn't ended (a hung GPU probe) is re-read less often (t6-vf-190). */
const FAST_READS = 90;
const SLOW_REREAD_MS = 10_000;
/** Reads after a work mode switch: the core starts or frees the dictation model after it (t6-vf-189).
 *  On a cold start the speech model loads first, so the row can sit unchanged for a long while: the
 *  watch ends when the row changes (Loading then carries it to the end), else after about two
 *  minutes (t6-vf-198). */
const WATCH_READS = 60;
/** A re-read that hasn't answered in this long counts as failed, so the next one is scheduled (t6-vf-203). */
const READ_TIMEOUT_MS = 15_000;
/** A switch the core answers with no event (it was already there): re-read work mode after this. */
const SWITCH_SETTLE_MS = 3000;
type R<T> = Promise<{ status: "ok"; data: T } | { status: "error"; error: string }>;
/** A read the core may not have yet: "command not found" is absent (null), never an error. */
const read = async <T,>(cmd: string): R<T | null> => {
  try {
    return { status: "ok", data: await invoke<T>(cmd) };
  } catch (err) {
    return isMissingCommand(err) ? { status: "ok", data: null } : { status: "error", error: errorText(err) };
  }
};
/** `reply`, or `none` once `ms` pass without one. */
const within = <T,>(reply: Promise<T>, ms: number, none: T): Promise<T> =>
  new Promise((resolve) => {
    const timer = setTimeout(() => resolve(none), ms);
    void reply.then((r) => {
      clearTimeout(timer);
      resolve(r);
    });
  });

/** The core's `work-mode` event (lib.rs): every change, whatever made it (this page, the tray, the
 *  idle timer, a failed start). `error` is set only on the Off after a failed start. */
type WorkState = "Off" | "Loading" | "On";
const WORK_MODE_EVENT = "work-mode";
const workEvent = (payload: unknown): { state: WorkState; error: string | null } | null => {
  if (!payload || typeof payload !== "object") return null;
  const { state, error } = payload as { state?: unknown; error?: unknown };
  if (state !== "Off" && state !== "Loading" && state !== "On") return null;
  return { state, error: state === "Off" && typeof error === "string" && error.trim() ? error.trim() : null };
};

const gb = (bytes: number) => (bytes / 1024 ** 3).toFixed(1);

/** Board 5: work mode, start with Windows, the two models and memory. */
export function Models() {
  const { t } = useTranslation();
  const away = useElsewhere();
  const [config] = useAiConfig();
  // No model is called missing until it is known what runs here.
  const settled = config !== undefined;
  // vc-hunt-M10: work-mode events are counted; a work_mode_get answer applies only if no event came
  // after it was asked, else the event's state stands (the answer is older than the event).
  const workEvents = useRef(0);
  const workLatest = useRef<boolean | null>(null);
  const workMode = useLoad(async (): R<boolean | null> => {
    const asked = workEvents.current;
    const r = await read<boolean>("work_mode_get");
    return workEvents.current === asked ? r : { status: "ok", data: workLatest.current };
  }, "work-mode");
  const idle = useLoad(() => read<IdleChoice>("work_mode_idle_get"), "work-mode-idle");

  // Every models_info read is numbered; a reply older than the newest one shown never replaces it
  // (t6-vf-203: the first read or a Retry answering after a newer re-read). A stale reply to the
  // page's own read hands back the newer rows instead.
  const infoAsked = useRef(0);
  const infoShown = useRef(0);
  const infoLatest = useRef<ModelsInfo | null>(null);
  const readInfo = async () => {
    const n = ++infoAsked.current;
    return { n, r: await read<ModelsInfo>("models_info") };
  };
  /** Records reply `n` as shown, unless a newer one already is. */
  const takeInfo = (n: number, data: ModelsInfo | null) => {
    if (n < infoShown.current) return false;
    infoShown.current = n;
    infoLatest.current = data;
    return true;
  };
  const info = useLoad(async (): R<ModelsInfo | null> => {
    const { n, r } = await readInfo();
    if (n < infoShown.current) return { status: "ok" as const, data: infoLatest.current };
    if (r.status === "ok") takeInfo(n, r.data);
    return r;
  }, "models-info");
  const [error, setError] = useState<string | null>(null);
  /** Why work mode didn't start, from the core's event. */
  const [workError, setWorkError] = useState<string | null>(null);
  /** The core's state from its last event (null: none yet; work_mode_get counts Loading as on). */
  const [workState, setWorkState] = useState<WorkState | null>(null);
  /** The switch was used and the core hasn't answered with an event yet. */
  const [switching, setSwitching] = useState(false);

  // Optimistic, rolled back with the reason if the core says no.
  const change = async <T,>(apply: (v: T) => void, from: T, to: T, call: () => Promise<unknown>) => {
    setError(null);
    apply(to);
    try {
      await call();
    } catch (err) {
      apply(from);
      setError(t("dictationSettings.saveFailed", { error: errorText(err) }));
    }
  };

  const idleOptions = [
    { value: "15" as const, label: t("dictationSettings.models.idle15") },
    { value: "30" as const, label: t("dictationSettings.models.idle30") },
    { value: "60" as const, label: t("dictationSettings.models.idle60") },
    { value: "never" as const, label: t("dictationSettings.models.idleNever") },
  ];
  const m = info.load.state === "ready" ? info.load.data : null;
  const byRole = m != null && m.dictation_model !== undefined && m.meeting_model !== undefined;
  // d165: the accuracy and meeting transcription models, read the way first run reads them.
  const more = m ? readModelsInfo(m) : null;
  /** Work mode as the core has it (null: not known). */
  const workOn = workMode.load.state === "ready" ? workMode.load.data : null;

  // A model loading, or work mode just switched: re-read quietly (no spinner) until it's ready or
  // failed. Each read, ok or not, schedules the next (t6-vf-188), keyed on a counter rather than on
  // the data, so a reply equal to the last one can't stop it (t6-vf-187).
  const anyLoading = byRole && [m.dictation_model, m.meeting_model].some((r) => r?.status.state === "Loading");
  const [reads, setReads] = useState(0);
  const [watch, setWatch] = useState(0);
  /** The dictation row's state when work mode was switched: the watch ends once a read differs. */
  const watchFrom = useRef<string | null>(null);
  /** The dictation row's state as last shown, for a watch started from an event. */
  const dictationNow = useRef<string | null>(null);
  dictationNow.current = m?.dictation_model?.status.state ?? null;
  const startWatch = useCallback(() => {
    watchFrom.current = dictationNow.current;
    setWatch(WATCH_READS);
  }, []);
  const polling = anyLoading || watch > 0;
  const pollStart = useRef<number | null>(null);
  const setInfo = info.set;
  useEffect(() => {
    if (!polling) {
      pollStart.current = null;
      return;
    }
    pollStart.current ??= reads;
    const delay = reads - pollStart.current < FAST_READS ? LOADING_REREAD_MS : SLOW_REREAD_MS;
    let live = true;
    const timer = setTimeout(() => {
      // A read that never answers ends as a failed one, so the next is still scheduled (t6-vf-203).
      // Only a reply newer than the rows shown counts; an older or failed one is a read that missed.
      void within(
        readInfo().then(({ n, r }) => (r.status === "ok" && r.data && takeInfo(n, r.data) ? r.data : null)),
        READ_TIMEOUT_MS,
        null,
      ).then((fresh) => {
        if (!live) return;
        const now = fresh ? fresh.dictation_model?.status.state : undefined;
        if (fresh) setInfo(fresh);
        setWatch((w) => (now !== undefined && now !== watchFrom.current ? 0 : Math.max(0, w - 1)));
        setReads((n) => n + 1);
      });
    }, delay);
    return () => {
      live = false;
      clearTimeout(timer);
    };
    // readInfo and takeInfo work on refs only, so they aren't dependencies.
  }, [polling, reads, setInfo]);

  // cl-audit-M1: a failed models_info says nothing about the models, so no card claims a state.
  const unchecked = info.load.state === "error" ? <StatusDot>{t("dictationSettings.models.notChecked")}</StatusDot> : undefined;

  // vc-hunt-M10: the switch follows the core's work-mode event, whatever made the change (this
  // page, the tray, the idle timer, a start that failed and fell back to Off). Each change also
  // re-reads the models, which work mode loads and frees.
  const setWorkOn = workMode.set;
  useEffect(() => {
    let live = true;
    const off = listen<unknown>(WORK_MODE_EVENT, ({ payload }) => {
      const e = workEvent(payload);
      if (!live || !e) return;
      workEvents.current++;
      workLatest.current = e.state !== "Off";
      setWorkState(e.state);
      setWorkOn(e.state !== "Off");
      setSwitching(false);
      if (e.state !== "Off") setWorkError(null);
      else if (e.error) setWorkError(e.error);
      startWatch();
    }).catch(() => () => {});
    return () => {
      live = false;
      void off.then((unlisten) => unlisten());
    };
  }, [setWorkOn, startWatch]);

  // The core changes nothing when work mode is already where the switch asked (an event missed
  // before this page listened), so no event comes: read the state again.
  useEffect(() => {
    if (!switching) return;
    let live = true;
    const timer = setTimeout(() => {
      const asked = workEvents.current;
      void read<boolean>("work_mode_get").then((r) => {
        if (!live || workEvents.current !== asked) return;
        if (r.status === "ok" && r.data !== null) setWorkOn(r.data);
        setSwitching(false);
      });
    }, SWITCH_SETTLE_MS);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [switching, setWorkOn]);

  /** Asks the core to switch; the switch moves when the core's event says it did. */
  const switchWorkMode = async (next: boolean) => {
    setError(null);
    setWorkError(null);
    setSwitching(true);
    try {
      await invoke("work_mode_set", { on: next });
      startWatch();
    } catch (err) {
      setSwitching(false);
      const key = next ? "dictationSettings.models.workModeOnFailed" : "dictationSettings.models.workModeOffFailed";
      setError(t(key, { error: errorText(err) }));
    }
  };

  return (
    <div className="ds-page">
      <header className="ds-head">
        <div>
          <h1><PenTitle shape={0}>{t("dictationSettings.models.title")}</PenTitle></h1>
          <p>{t("dictationSettings.models.description")}</p>
        </div>
      </header>
      {away.length > 0 && (
        <p className="ds-callout" role="note">
          {t("dictationSettings.models.elsewhere", { places: [...new Set(away.map((f) => f.runs_on.name))].join(", ") })}
        </p>
      )}
      {error && (
        <p className="ds-error" role="alert">
          {error}
        </p>
      )}
      {workError && (
        <p className="ds-error" role="alert">
          {t("dictationSettings.models.workModeFailed", { error: workError })}
        </p>
      )}
      <section className="ds-card">
        <ul className="ds-rows">
          {(
            <Row
              id="ds-wm"
              title={t("dictationSettings.models.workMode")}
              help={
                workState === "Loading"
                  ? t("dictationSettings.models.workModeStarting")
                  : t("dictationSettings.models.workModeHelp")
              }
              load={workMode.load}
              onRetry={workMode.reload}
            >
              {(on: boolean) => (
                <Switch
                  checked={on}
                  labelledBy="ds-wm"
                  disabled={switching}
                  aria-busy={switching || undefined}
                  onChange={(next) => void switchWorkMode(next)}
                />
              )}
            </Row>
          )}
          {(
            <Row id="ds-idle" title={t("dictationSettings.models.idle")} help={t("dictationSettings.models.idleHelp")} load={idle.load} onRetry={idle.reload}>
              {(value: IdleChoice) => (
                <Segmented
                  label={t("dictationSettings.models.idle")}
                  value={value}
                  options={idleOptions}
                  onChange={(next) => void change(idle.set, value, next, () => invoke("work_mode_idle_set", { v: next }))}
                />
              )}
            </Row>
          )}
          {/* Design pass 14 (CoS ruling): startup is app-wide and lives in General only. */}
          <li className="ds-row">
            <button type="button" className="ds-link" onClick={() => openSection("general")}>
              {t("dictationSettings.models.startupLink")}
            </button>
          </li>
        </ul>
      </section>

      {info.load.state === "error" && (
        <div className="ds-inline" role="alert">
          <p className="ds-error">{t("dictationSettings.models.infoFailed", { error: info.load.error })}</p>
          <Button size="sm" onClick={info.reload}>
            {t("dictationSettings.retry")}
          </Button>
        </div>
      )}
      {/* cl-audit-M3: the cards' h3s sit under an h2, not straight under the page's h1. */}
      <h2 className="ds-sr">{t("dictationSettings.models.inUseHeading")}</h2>
      <div className="ds-models">
        <ModelCard
          id="ds-m-speech"
          status={unchecked}
          title={t("dictationSettings.models.speech")}
          about={t("dictationSettings.models.speechAbout")}
          // "Never uploads" is only true while the final text is made here.
          meta={away.some((f) => f.feature === "final_speech") ? "" : t("dictationSettings.models.speechLocal")}
          loading={info.load.state === "loading" || !settled}
          present={settled ? m?.speech_present : undefined}
          away={notHere(config, "live_speech")}
          loaded={m?.speech_loaded}
          dir={m?.models_dir}
        />
        {more && more.finalPass !== "off" && (
          <PresenceCard
            id="ds-m-pass"
            title={t("dictationSettings.models.finalPass")}
            about={t("dictationSettings.models.finalPassAbout")}
            presence={more.finalPass}
            dir={m?.models_dir}
          />
        )}
        {/* t6-vf-200: no text model card until the read is in; a failed read shows its error above. */}
        {info.load.state !== "ready" || !settled ? null : byRole ? (
          <>
            <RoleCard
              id="ds-m-dictation"
              title={t("dictationSettings.models.dictationModel")}
              about={t("dictationSettings.models.dictationAbout")}
              unloaded={
                // t6-vf-201: on, yet not loaded (a meeting freed it): it doesn't "load in work mode".
                workOn === true ? t("dictationSettings.models.notLoaded") : t("dictationSettings.models.inWorkMode")
              }
              info={m.dictation_model ?? null}
              away={notHere(config, "writing")}
              dir={m.models_dir}
            />
            <RoleCard
              id="ds-m-meeting"
              title={t("dictationSettings.models.meetingModel")}
              about={t("dictationSettings.models.meetingAbout")}
              unloaded={t("dictationSettings.models.meetingUnloaded")}
              info={m.meeting_model ?? null}
              away={notHere(config, "meeting_summary", "rulesheet")}
              dir={m.models_dir}
              showShared
            />
          </>
        ) : (
          <ModelCard
            id="ds-m-writer"
            title={t("dictationSettings.models.writer")}
            about={t("dictationSettings.models.writerAbout")}
            meta={
              m?.need_bytes && m.ctx_size
                ? t("dictationSettings.models.writerNeeds", { gb: gb(m.need_bytes), ctx: m.ctx_size })
                : t("dictationSettings.models.writerChosen")
            }
            loading={false}
            present={m?.writer_present ?? undefined}
            away={notHere(config, "writing", "rulesheet", "meeting_summary")}
            elsewhere
            loaded={m?.writer_loaded}
            dir={m?.models_dir}
          />
        )}
        {more && (
          <PresenceCard
            id="ds-m-meeting-speech"
            title={t("dictationSettings.models.meetingSpeech")}
            about={t("dictationSettings.models.meetingSpeechAbout")}
            presence={more.meetingSpeech}
            dir={m?.models_dir}
          />
        )}
      </div>

      <NotesFolder />

      {m?.used_bytes != null && m.budget_bytes ? (
        <section className="ds-card ds-model">
          <div className="ds-mem">
            <span>{t("dictationSettings.models.memory")}</span>
            <span>{t("dictationSettings.models.memoryOf", { used: gb(m.used_bytes), budget: gb(m.budget_bytes) })}</span>
          </div>
          <Progress value={(m.used_bytes / m.budget_bytes) * 100} label={t("dictationSettings.models.memory")} />
          <p className="ds-meta">
            {m.models_dir
              ? t("dictationSettings.models.memoryHelpAt", { dir: m.models_dir })
              : t("dictationSettings.models.memoryHelp")}
          </p>
        </section>
      ) : null}
    </div>
  );
}

/** One setting row: its control once read, a spinner while reading, the reason and a retry if the read failed. */
function Row<T>({
  id,
  title,
  help,
  load,
  onRetry,
  children,
}: {
  id: string;
  title: string;
  help: string;
  load: Load<T | null>;
  onRetry: () => void;
  children: (value: T) => ReactNode;
}) {
  const { t } = useTranslation();
  if (load.state === "ready" && load.data === null) return null; // the core doesn't offer it yet
  return (
    <li className="ds-row">
      <div className="ds-row__text">
        <strong id={id}>{title}</strong>
        <span>{load.state === "error" ? t("dictationSettings.models.readFailed", { error: load.error }) : help}</span>
      </div>
      {load.state === "loading" && <Spinner label={t("dictationSettings.loading")} />}
      {load.state === "error" && (
        <Button size="sm" onClick={onRetry}>
          {t("dictationSettings.retry")}
        </Button>
      )}
      {load.state === "ready" && load.data !== null && children(load.data)}
    </li>
  );
}

/** A text model by role (t6 Task 16): its file, what it needs, and its download and load state. */
function RoleCard(props: {
  id: string;
  title: string;
  about: string;
  /** What an unloaded model says: when it loads. */
  unloaded: string;
  info: TextModelInfo | null;
  dir?: string | null;
  away?: NotHere | null;
  /** Say when one copy serves both roles (once, on the notes row). */
  showShared?: boolean;
}) {
  const { t } = useTranslation();
  const { id, title, about, unloaded, info, dir, showShared, away } = props;
  if (away) return <ModelCard id={id} title={title} about={about} meta="" loading={false} away={away} />;
  if (!info)
    return (
      <ModelCard
        id={id}
        title={title}
        about={about}
        meta={t("dictationSettings.models.roleUnknown")}
        loading={false}
        status={null}
        said=""
      />
    );
  const s = info.status;
  let status: ReactNode;
  let said: string | undefined;
  if (!info.present) status = undefined; // ModelCard says "Not downloaded"
  else if (s.state === "Failed") {
    said = t("dictationSettings.models.failed");
    status = <StatusDot hue="coral">{said}</StatusDot>;
  } else if (s.state === "Loading") {
    said = t("dictationSettings.models.loadingModel");
    status = <StatusDot live>{said}</StatusDot>;
  } else if (s.state === "Ready") {
    said = t("dictationSettings.models.loaded");
    status = <StatusDot hue="foam">{said}</StatusDot>;
  } else {
    said = unloaded;
    status = <StatusDot>{said}</StatusDot>;
  }
  const needs =
    info.need_bytes && info.ctx_size
      ? t("dictationSettings.models.roleNeeds", { model: info.model, gb: gb(info.need_bytes), ctx: info.ctx_size })
      : info.model;
  return (
    <ModelCard
      id={id}
      title={title}
      about={about}
      meta={showShared && info.shared ? `${needs} ${t("dictationSettings.models.shared")}` : needs}
      loading={false}
      present={info.present ?? undefined}
      dir={dir}
      elsewhere
      status={status}
      said={said}
      problem={
        info.present && s.state === "Failed"
          ? t("dictationSettings.models.failedDetails", { reason: s.reason })
          : undefined
      }
    />
  );
}

/**
 * A model the core reports only as on this PC or missing (d165: the accuracy model and meeting
 * transcription's). A core that doesn't report it (unknown) shows no card, never a guess.
 */
function PresenceCard(props: { id: string; title: string; about: string; presence: Presence; dir?: string | null }) {
  const { t } = useTranslation();
  const { id, title, about, presence, dir } = props;
  if (presence === "unknown") return null;
  const present = presence === "present";
  // Missing: ModelCard's own status and fix, as for the other models.
  return (
    <ModelCard
      id={id}
      title={title}
      about={about}
      meta={t("dictationSettings.models.speechLocal")}
      loading={false}
      present={present}
      dir={dir}
      status={present ? <StatusDot hue="foam">{t("dictationSettings.models.onPc")}</StatusDot> : undefined}
      said={present ? t("dictationSettings.models.onPc") : undefined}
    />
  );
}

/** What a card's live region says: nothing when the card first shows its state (opening the page
 *  announces nothing), then each change of it (t6-vf-202). A card still reading has nothing to say
 *  yet, so its first state isn't a change either. */
function useAnnouncement(text: string): string {
  const last = useRef(text);
  const [said, setSaid] = useState("");
  useEffect(() => {
    if (text === last.current) return;
    const first = last.current === "";
    last.current = text;
    if (!first) setSaid(text);
  }, [text]);
  return said;
}

function ModelCard(props: {
  id: string;
  title: string;
  about: string;
  meta: string;
  loading: boolean;
  present?: boolean;
  loaded?: boolean;
  dir?: string | null;
  /** Replaces the status worked out from present/loaded (null: none). */
  status?: ReactNode;
  /** The words of a replaced status, for the announcement ("" or absent: nothing to say). */
  said?: string;
  /** The card's error, under its meta. */
  problem?: string;
  /** Writing done elsewhere, or live words off: there is no model to look for. */
  away?: NotHere | null;
  /** A writing model: when missing, writing can run elsewhere instead. */
  elsewhere?: boolean;
}) {
  const { t } = useTranslation();
  const { id, title, about, loading, loaded, dir, problem, away, elsewhere } = props;
  const present = away ? undefined : props.present;
  const meta = !away
    ? props.meta
    : away.off
      ? t("dictationSettings.models.liveOff")
      : `${t("dictationSettings.models.runsAt", { name: away.names })}. ${t("dictationSettings.models.nothingToDownload")}`;
  let status: ReactNode;
  let said = "";
  const dot = (text: string, hue?: "coral" | "foam") => {
    said = text;
    return <StatusDot hue={hue}>{text}</StatusDot>;
  };
  if (away) status = null;
  else if (props.status !== undefined) {
    status = props.status;
    said = props.said ?? "";
  } else if (loading) status = <Spinner label={t("dictationSettings.loading")} />;
  else if (present === false) status = dot(t("dictationSettings.models.missing"), "coral");
  else if (loaded === true) status = dot(t("dictationSettings.models.loaded"), "foam");
  else if (loaded === false) status = dot(t("dictationSettings.models.notLoaded"));
  else status = dot(t("dictationSettings.models.inWorkMode"));
  // t6-vf-202: one region per card, read whole: the card's name, its state and any details.
  const announcement = useAnnouncement(
    !said
      ? ""
      : problem
        ? t("dictationSettings.models.announceDetails", { title, status: said, details: problem })
        : t("dictationSettings.models.announce", { title, status: said }),
  );
  return (
    <section className="ds-card ds-model" aria-labelledby={id}>
      <div className="ds-model__head">
        <h3 id={id}>{title}</h3>
        {status}
      </div>
      <span className="sr-only" aria-live="polite" aria-atomic="true">
        {announcement}
      </span>
      <p className="ds-soft">{about}</p>
      {present === false ? (
        <p className="ds-error">
          {dir ? t("dictationSettings.models.missingFixAt", { dir }) : t("dictationSettings.models.missingFix")}
          {elsewhere && ` ${t("dictationSettings.models.missingElsewhere")}`}
        </p>
      ) : (
        <p className="ds-meta">{meta}</p>
      )}
      {problem && <p className="ds-error">{problem}</p>}
    </section>
  );
}
