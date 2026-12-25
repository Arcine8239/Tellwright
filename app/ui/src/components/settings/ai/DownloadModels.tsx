// The app's own model download: what it takes, each model's licence, and how far it is. Nothing starts
// without a click, and a state the core reports is said as it is. One download runs at a time and every
// panel hears every report, so a panel takes only those about its own set.
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { useTranslation } from "react-i18next";
import { events } from "@/bindings";
import { Button, Progress } from "@/design/primitives";
import { appLocale } from "@/lib/utils/appLocale";
import { downloadApi, type ModelSet, type ModelsDownload, type ModelsPlan } from "./download";
import "./aiModels.css";

/** Counted in thousands, as the sizes this app states everywhere else are. */
export function size(bytes: number): string {
  const [value, unit] = bytes >= 1e9 ? [bytes / 1e9, "GB"] : [bytes / 1e6, "MB"];
  const digits = value >= 100 ? 0 : 1;
  return `${new Intl.NumberFormat(appLocale(), { maximumFractionDigits: digits }).format(value)} ${unit}`;
}

const isPlan = (p: unknown): p is ModelsPlan =>
  typeof (p as ModelsPlan | null)?.left_bytes === "number" && Array.isArray((p as ModelsPlan).models);

const TERMS = "https://www.anthropic.com/legal/commercial-terms";
const USAGE_POLICY = "https://www.anthropic.com/legal/aup";

/** A web page, opened in the user's browser. */
const Link = ({ url, children }: { url: string | undefined; children: ReactNode }) => (
  <button type="button" className="ai-link" onClick={() => url && void openUrl(url).catch(() => {})}>
    {children}
  </button>
);

/** Whether a report about `other` says something about a panel for `set`: speech is part of full. */
const about = (set: ModelSet, other: ModelSet | null) => other === set || (set !== "agent" && other !== null && other !== "agent");
const busyWith = (d: ModelsDownload | undefined) =>
  d?.state === "running" || d?.state === "checking" || d?.state === "unpacking";

type Props = {
  set: ModelSet;
  onDone: () => void;
  compact?: boolean;
  more?: ReactNode;
  card?: { title?: string; text?: string };
  onNeeded?: (needed: boolean) => void;
};

/**
 * `onDone` is called as files arrive: once the speech files are in, and again at the end. `compact`
 * (setup, at the smallest window) keeps the licences and the folder behind one line, with `more`. A
 * `card` frames the panel, so two on one page stay apart; `onNeeded` says whether there is still
 * something to fetch.
 */
export function DownloadModels({ set, onDone, compact, more, card, onNeeded }: Props) {
  const { t } = useTranslation();
  /** undefined while it is read, null when it can't be. */
  const [plan, setPlan] = useState<ModelsPlan | null>();
  const [live, setLive] = useState<ModelsDownload>();
  /** The last report about another set, and what a click on Download was answered with. */
  const [elsewhere, setElsewhere] = useState<ModelsDownload>();
  const [answer, setAnswer] = useState<"waiting" | "starting" | "startingPaused" | "dropped">();
  const [starting, setStarting] = useState(false);
  const [refused, setRefused] = useState(false);
  /** A finished download no longer counts: what it fetched has since been set aside. */
  const [gone, setGone] = useState(false);
  const told = useRef(false);
  const toldSpeech = useRef(false);

  const read = useCallback(async () => {
    setPlan(undefined);
    const read: unknown = await downloadApi.plan(set).catch(() => null);
    setPlan(isPlan(read) ? read : null);
  }, [set]);

  useEffect(() => {
    const off = downloadApi
      .onChanged((d) => {
        // A report about this set means its turn has come; a pause drops what was waiting.
        if (about(set, d.set)) setAnswer(undefined);
        else if (d.state === "paused") setAnswer((was) => (was === "waiting" ? "dropped" : was));
        if (about(set, d.set)) {
          setLive(d);
          setGone(false);
        } else setElsewhere(d);
      })
      .catch(() => undefined);
    void read();
    return () => void off.then((f) => f?.());
  }, [read, set]);

  // The core sets an agent program that fails its check aside and reports the agent in error: the plan
  // read before that is out of date. Read again behind what is shown; a read that fails changes nothing.
  useEffect(() => {
    if (set !== "agent") return;
    const again = async () => {
      const fresh: unknown = await downloadApi.plan(set).catch(() => null);
      if (!isPlan(fresh)) return;
      setPlan(fresh);
      if (fresh.left_bytes === 0) return;
      setGone(true);
      told.current = false;
    };
    // A window with no event API just doesn't follow the agent.
    const off = (async () =>
      events.agent.listen(({ payload }) => {
        if (payload.type === "State" && payload.state === "error") void again();
      }))().catch(() => undefined);
    return () => void off.then((f) => f?.());
  }, [set]);

  // A report that has arrived since the plan was read is newer than the plan's own.
  const planned = plan?.download;
  const now = live ?? (planned && about(set, planned.set) ? planned : undefined);
  const other = elsewhere ?? (planned && !about(set, planned.set) ? planned : undefined);
  // "Done" says nothing about this set unless what finished holds all of it.
  const covered = now?.set === set || (set === "speech" && now?.set === "full");
  const state = !now || !plan || (now.state === "done" && (!covered || gone) && plan.left_bytes > 0) ? "idle" : now.state;
  const answered = state === "idle" ? answer : undefined;

  // The speech files come first, so dictation works while the rest is still on its way.
  const speechIn = state === "running" && now?.speech_ready === true;
  useEffect(() => {
    if (!speechIn || toldSpeech.current) return;
    toldSpeech.current = true;
    // Once per arrival: already in when the panel opened is what the page saw for itself.
    if (live) onDone();
  }, [speechIn, onDone, live]);

  useEffect(() => {
    if (state !== "done" || told.current) return;
    told.current = true;
    onDone();
  }, [state, onDone]);

  const needed = !!plan && plan.left_bytes > 0 && state !== "done";
  useEffect(() => {
    onNeeded?.(needed);
  }, [needed, onNeeded]);

  const start = async () => {
    setRefused(false);
    setStarting(true);
    // Said at once. A set that failed for want of a connection may only be waiting to try again, with
    // this one behind it; a paused one stays paused.
    const behind = busyWith(other) || (other?.state === "failed" && other.reason === "offline");
    setAnswer(behind ? "waiting" : other?.state === "paused" ? "startingPaused" : "starting");
    try {
      await downloadApi.start(set);
    } catch {
      setAnswer(undefined);
      setRefused(true);
    } finally {
      setStarting(false);
    }
  };

  const framed = (body: ReactNode) =>
    card ? (
      <section className="ai-card" aria-label={card.title}>
        {card.title && <h2>{card.title}</h2>}
        {card.text && <p className="w-hint">{card.text}</p>}
        {body}
      </section>
    ) : (
      body
    );

  if (plan === undefined) return null;
  if (plan === null)
    return framed(
      <div className="ai-download">
        <p className="w-field__error" role="alert">
          {t("aiModels.download.planFailed")}
        </p>
        <Button variant="secondary" size="sm" onClick={() => void read()}>
          {t("aiModels.download.again")}
        </Button>
      </div>,
    );
  if (state === "idle" && plan.left_bytes === 0) return null;

  const total = now?.total_bytes || plan.left_bytes;
  const done = now?.done_bytes ?? 0;
  const noSpace = plan.free_bytes !== null && plan.free_bytes < plan.need_bytes;
  const toCome = plan.models.filter((m) => !m.present);
  const progress = (
    <>
      <Progress value={total > 0 ? (done / total) * 100 : 0} label={t("aiModels.download.bar")} />
      <p>{t("aiModels.download.progress", { done: size(done), total: size(total) })}</p>
    </>
  );

  const folder = (
    <span className="block" dir="auto">
      {t("aiModels.download.folder", { folder: plan.folder })}
    </span>
  );
  const go = (
    <Button variant="primary" disabled={noSpace || starting || (answered !== undefined && answered !== "dropped")} onClick={() => void start()}>
      {t("aiModels.download.start", { size: size(plan.left_bytes) })}
    </Button>
  );
  const licences = (
    <div className="ai-licences">
      <p className="w-hint">{t("aiModels.download.licences")}</p>
      <ul>
        {toCome.map((m) => {
          // Some licences come with their address, which is for a link, not for reading.
          const at = /^(.*?)\s*\((https:\/\/[^)\s]+)\)$/.exec(m.licence);
          return (
            <li key={m.name}>
              <Link url={m.source_page}>{m.name}</Link>
              {at ? <Link url={at[2]}>{at[1]}</Link> : <span>{m.licence}</span>}
            </li>
          );
        })}
      </ul>
    </div>
  );

  return framed(
    <div className="ai-download">
      {state === "idle" && (
        <>
          {set === "agent" && <p>{t("aiModels.download.agent", { size: size(plan.left_bytes) })}</p>}
          {compact ? (
            <div className="ai-download__go">
              {go}
              {!noSpace && plan.free_bytes !== null && <span className="w-hint">{t("aiModels.download.free", { free: size(plan.free_bytes) })}</span>}
            </div>
          ) : (
            go
          )}
          {answered && <p role="status">{t(`aiModels.download.${answered}`)}</p>}
          {noSpace && (
            <p className="w-field__error">
              {t("aiModels.download.noSpace", { need: size(plan.need_bytes), free: size(plan.free_bytes ?? 0) })}
            </p>
          )}
          {!compact && (
            <p className="w-hint">
              {!noSpace && plan.free_bytes !== null && <span className="block">{t("aiModels.download.free", { free: size(plan.free_bytes) })}</span>}
              {folder}
            </p>
          )}
          {set === "agent" ? (
            // Where it comes from and the terms the click takes it under.
            <ul className="ai-terms">
              <li>
                <Link url={toCome[0]?.source_page}>{t("aiModels.download.agentSource")}</Link>
              </li>
              <li>
                <Link url={TERMS}>{t("aiModels.download.commercialTerms")}</Link>
              </li>
              <li>
                <Link url={USAGE_POLICY}>{t("aiModels.download.usagePolicy")}</Link>
              </li>
            </ul>
          ) : compact ? (
            <details className="ai-more">
              <summary>{t("aiModels.download.more")}</summary>
              {more}
              <p className="w-hint">{folder}</p>
              {licences}
            </details>
          ) : (
            licences
          )}
        </>
      )}
      {(state === "running" || state === "paused") && progress}
      {state === "running" && (
        <>
          {speechIn && <p role="status">{t("aiModels.download.speechReady")}</p>}
          <p className="w-hint">{t("aiModels.download.background")}</p>
          <Button variant="secondary" size="sm" onClick={() => void downloadApi.pause().catch(() => {})}>
            {t("aiModels.download.pause")}
          </Button>
        </>
      )}
      {state === "paused" && (
        <>
          <p>{t("aiModels.download.paused")}</p>
          <Button variant="primary" size="sm" disabled={starting} onClick={() => void start()}>
            {t("aiModels.download.resume")}
          </Button>
        </>
      )}
      {(state === "checking" || state === "unpacking") && <p role="status">{t(`aiModels.download.${state}`)}</p>}
      {state === "done" && <p role="status">{t(set === "agent" ? "aiModels.download.doneAgent" : "aiModels.download.done")}</p>}
      {state === "failed" && (
        <>
          <p className="w-field__error" role="alert">
            {now?.reason ? t(`aiModels.download.reason.${now.reason}`) : t("aiModels.download.startFailed")}
          </p>
          <Button variant="secondary" size="sm" disabled={starting} onClick={() => void start()}>
            {t("aiModels.download.again")}
          </Button>
        </>
      )}
      {refused && (
        <p className="w-field__error" role="alert">
          {t("aiModels.download.startFailed")}
        </p>
      )}
    </div>,
  );
}
