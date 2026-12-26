import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import {
  AlertTriangle,
  ArrowLeft,
  BrainCircuit,
  
  Check,
  ChevronRight,
  CircleAlert,
  CirclePause,
  CircleX,
  Clock,
  Keyboard,
  Loader,
  
  Mic,
  Repeat,
  
  Search,
  
  
  X,
} from "lucide-react";
import type { AgentJobs, LogRow, RequestRow } from "@/bindings";
import { Activity } from "./Activity";
import { ruleWords } from "./logWords";
import { formatUsd } from "./scheduleText";
import { JobLessons } from "./Lessons";
import { ReplyBox } from "./ReplyBox";
import { StopAll } from "./StopAll";
import { Empty, LoadError, Skeleton } from "./parts";
import { formatDuration, formatTokens, isLive, jobsWithAsks, modelName, orderJobs, placeAsks, isQuietStep, liveStep, type JobItem, type JobStep } from "./jobModel";
import { jobContinue, jobSeen, jobSteps, jobStop } from "./jobsApi";
import { useAgentKey } from "./agentKey";
import { effectLine } from "./effectLine";
import { Framed, HOLE, Isolated } from "./Isolated";
import { shown } from "./text";
import { cleanStep } from "./pageContent";
import { AnswerMarkdown } from "./AnswerMarkdown";

/**
 * The Jobs tab (t6-31, decision 70): every job, needs-you first, each opening to its whole timeline.
 * Approvals live in their job; a waiting one sits at the top of the job's detail so Allow and Deny are
 * in view (G8). The flat activity log stays one click away for lines that belong to no job.
 */
export function Jobs({
  jobs,
  requests,
  log,
  failed,
  onRetry,
  renderAsk,
  stepTick,
  open,
  onOpen,
}: {
  jobs: AgentJobs | null;
  requests: RequestRow[] | null;
  log: LogRow[] | null;
  failed: Partial<Record<"requests" | "log" | "jobs", string>>;
  onRetry: (what: "requests" | "log" | "jobs") => void;
  /** The approval card for one ask (Panel's Request: summary, detail, target, Allow and Deny). */
  /** inStep: the card sits at its approval step, whose title already says the effect (F2). */
  renderAsk: (ask: RequestRow, inStep?: boolean) => ReactNode;
  /** The last Step event: the open job reads its steps again when it is this job's. */
  stepTick: { job: string; n: number } | null;
  /** The open job (Panel shows it as the whole page, as the mockup does), or null for the list. */
  open: string | null;
  onOpen: (id: string | null) => void;
}) {
  const { t } = useTranslation();
  const setOpen = onOpen;
  const [showLog, setShowLog] = useState(false);
  const items = useMemo(() => (requests ? jobsWithAsks(jobs?.jobs ?? [], requests) : null), [jobs, requests]);
  const job = open ? items?.find((j) => j.id === open) : undefined;

  // A reply's new job opens once the list has it, unless the user has left that page meanwhile.
  const [next, setNext] = useState<{ from: string; to: string } | null>(null);
  useEffect(() => {
    if (!next) return;
    if (open !== next.from) return setNext(null);
    if (items?.some((j) => j.id === next.to)) {
      setNext(null);
      setOpen(next.to);
    }
  }, [next, open, items, setOpen]);

  // A job that's gone (an ask answered, its job not listed) closes its detail, once both lists are in.
  useEffect(() => {
    if (open && items && jobs && !job) setOpen(null);
  }, [open, items, jobs, job, setOpen]);

  if (showLog)
    return (
      <div className="aj-log">
        <BackButton onClick={() => setShowLog(false)} />
        <h2 className="aj-log__title">{t("agent.jobs.fullLog")}</h2>
        {failed.log ? (
          <LoadError title={t("agent.load.activity")} error={failed.log} onRetry={() => onRetry("log")} />
        ) : (
          <Activity rows={log} />
        )}
      </div>
    );

  // Keyed by job: another job opens fresh, with its own fold state, ceiling answer and seen (VC L3).
  if (job)
    return (
      <JobDetail
        key={job.id}
        job={job}
        log={log}
        renderAsk={renderAsk}
        stepTick={stepTick}
        onBack={() => setOpen(null)}
        onReplied={(to) => {
          setNext({ from: job.id, to });
          onRetry("jobs");
        }}
      />
    );

  return (
    <div className="aj-jobs">
      {failed.requests && <LoadError title={t("agent.load.requests")} error={failed.requests} onRetry={() => onRetry("requests")} />}
      {failed.jobs && <LoadError title={t("agent.load.jobs")} error={failed.jobs} onRetry={() => onRetry("jobs")} />}
      {!failed.requests && !items && <Skeleton />}
      {items && <JobList items={items} onOpen={setOpen} />}
      <button type="button" className="agent-link aj-log__open" onClick={() => setShowLog(true)}>
        {t("agent.jobs.fullLog")}
      </button>
    </div>
  );
}

function BackButton({ onClick }: { onClick: () => void }) {
  const { t } = useTranslation();
  return (
    <button type="button" className="agent-link aj-back" onClick={onClick}>
      <ArrowLeft size={14} aria-hidden /> {t("agent.jobs.back")}
    </button>
  );
}

/* ---- The list ------------------------------------------------------------------------------- */

const STATUS_ICON: Record<string, ReactNode> = {
  waiting: <CirclePause size={14} aria-hidden />,
  ceiling: <CirclePause size={14} aria-hidden />,
  queued: <Clock size={14} aria-hidden />,
  running: <Loader size={14} aria-hidden className="aj-spin" />,
  // d195: running, but the sidecar has said nothing about it for 3 minutes.
  not_responding: <CircleAlert size={14} aria-hidden />,
  paused: <CirclePause size={14} aria-hidden />,
  // Done is an ink tick and Declined a struck ink line: told apart by shape, never by colour alone.
  done: <Check size={14} strokeWidth={2.75} aria-hidden data-mark="tick" />,
  error: <CircleAlert size={14} aria-hidden />,
  cancelled: <CircleX size={14} aria-hidden />,
  // F1 (Agent AI's JobRow.status "declined"): the user said no to one of its requests and it left no result.
  declined: (
    <svg className="aj-struck" width={14} height={14} viewBox="0 0 14 14" aria-hidden data-mark="line">
      <path d="M2 9c3-1 7-2 10-3.5" />
    </svg>
  ),
};
const KNOWN_STATUS = new Set(Object.keys(STATUS_ICON));

/** A job's status; a $2 pause says what the job has spent, since each further $2 asks again (VC L8). */
function StatusTag({ status, spent }: { status: string; spent: number }) {
  const { t, i18n } = useTranslation();
  const s = KNOWN_STATUS.has(status) ? status : "done";
  return (
    <span className="aj-status" data-status={s}>
      {STATUS_ICON[s]}
      {t(`agent.jobs.status.${s}`, { spent: formatUsd(spent, i18n.language) })}
    </span>
  );
}

const SOURCE_ICON: Record<string, ReactNode> = {
  voice: <Mic size={12} aria-hidden />,
  typed: <Keyboard size={12} aria-hidden />,
  schedule: <Repeat size={12} aria-hidden />,
};

function Source({ source }: { source: string | null | undefined }) {
  const { t } = useTranslation();
  if (!source || !SOURCE_ICON[source]) return null;
  return (
    <span className="aj-source">
      {SOURCE_ICON[source]}
      {t(`agent.jobs.source.${source}`)}
    </span>
  );
}

function useWhen() {
  const { i18n } = useTranslation();
  return (iso: string) => {
    const d = new Date(iso);
    if (Number.isNaN(d.getTime())) return "";
    const today = new Date().toDateString() === d.toDateString();
    return new Intl.DateTimeFormat(
      i18n.language,
      today ? { hour: "numeric", minute: "2-digit" } : { weekday: "short", hour: "numeric", minute: "2-digit" },
    ).format(d);
  };
}

function JobList({ items, onOpen }: { items: JobItem[]; onOpen: (id: string) => void }) {
  const { t, i18n } = useTranslation();
  const when = useWhen();
  const [q, setQ] = useState("");
  const agentKey = useAgentKey();
  const rows = useMemo(() => {
    const needle = q.trim().toLowerCase();
    return orderJobs(items).filter((j) => !needle || `${j.text} ${j.headline ?? ""}`.toLowerCase().includes(needle));
  }, [items, q]);

  if (items.length === 0)
    return (
      <Empty title={t("agent.jobs.emptyTitle")} body={t("agent.jobs.emptyLine")}>
        <details className="agent-how">
          <summary>{t("agent.jobs.howAsks")}</summary>
          <p>{t("agent.jobs.emptyAsks")}</p>
          <p>{agentKey ? t("agent.jobs.emptyBody", { key: agentKey }) : t("agent.jobs.emptyBodyNoKey")}</p>
        </details>
      </Empty>
    );
  return (
    <>
      <label className="aj-search">
        <Search size={14} aria-hidden />
        <input
          type="search"
          value={q}
          onChange={(e) => setQ(e.target.value)}
          placeholder={t("agent.jobs.search")}
          aria-label={t("agent.jobs.search")}
        />
      </label>
      {rows.length === 0 ? (
        <p className="aj-none">{t("agent.jobs.noMatch")}</p>
      ) : (
        <ul className="aj-list">
          {rows.map((j) => (
            <li key={j.id}>
              <button
                type="button"
                className="aj-row"
                data-testid={`job-row-${j.id}`}
                data-status={j.status}
                data-asks={j.asks.map((a) => a.id).join(" ") || undefined}
                onClick={() => onOpen(j.id)}
              >
                <span className="aj-row__top">
                  <StatusTag status={j.status} spent={j.cost_usd} />
                  <span className="aj-row__meta">
                    <Source source={j.source} />
                    <time dateTime={j.created_at}>{when(j.created_at)}</time>
                    {j.models && j.models.length > 0 && <span>{j.models.map((m) => modelName(m).split(" ")[0]).join(" → ")}</span>}
                    <span className="aj-num">{formatUsd(j.cost_usd, i18n.language)}</span>
                  </span>
                </span>
                <span className="aj-row__request" dir="auto">
                  {j.text}
                </span>
                {/* A ceiling pause's headline is the core's "Continue?", said by the waiting line below. */}
                {j.headline && j.status !== "ceiling" && (
                  <span className="aj-row__headline" data-status={j.status} dir="auto">
                    <AnswerMarkdown inline text={j.headline} />
                  </span>
                )}
                {j.asks.length > 0 && (
                  <span className="aj-row__waiting" dir="auto">
                    <Framed line={t("agent.jobs.waitingFor", { what: HOLE })} what={shown(j.asks[0].summary)} />
                  </span>
                )}
                {j.status === "ceiling" && <span className="aj-row__waiting">{t("agent.jobs.ceilingRow", { spent: formatUsd(j.cost_usd, i18n.language) })}</span>}
                {/* The row opens the job; its answer is given on the exact card there (d233). */}
                {(j.asks.length > 0 || j.status === "waiting" || j.status === "ceiling") && <span className="aj-row__open">{t("agent.jobs.open")}</span>}
                <ChevronRight className="aj-row__chev" size={16} aria-hidden />
              </button>
            </li>
          ))}
        </ul>
      )}
    </>
  );
}

/* ---- The detail: the timeline ---------------------------------------------------------------- */

function JobDetail({
  job,
  log,
  renderAsk,
  stepTick,
  onBack,
  onReplied,
}: {
  job: JobItem;
  log: LogRow[] | null;
  /** inStep: the card sits at its approval step, whose title already says the effect (F2). */
  renderAsk: (ask: RequestRow, inStep?: boolean) => ReactNode;
  stepTick: { job: string; n: number } | null;
  onBack: () => void;
  /** A reply was taken: the new job's id. */
  onReplied: (job: string) => void;
}) {
  const { t, i18n } = useTranslation();
  const when = useWhen();
  const [steps, setSteps] = useState<JobStep[] | null>(null);
  const [all, setAll] = useState(false);
  const [whole, setWhole] = useState(false);
  // The answer to this pause only: a new status (running, then maybe a later pause) asks afresh (VC L1).
  const [answer, setAnswer] = useState<{ ok: boolean; text: string } | null>(null);
  const [answering, setAnswering] = useState(false);
  useEffect(() => setAnswer(null), [job.status]);
  const [stepsFailed, setStepsFailed] = useState<string | null>(null);
  const [stepsTry, setStepsTry] = useState(0);
  const seenSent = useRef(false);
  const heading = useRef<HTMLHeadingElement>(null);
  const article = useRef<HTMLElement>(null);
  const jumped = useRef<string | null>(null);

  // A waiting ask is its approval step's card, in the timeline as mocked (t6-31). "Waiting for you
  // below" takes you there and focuses the card (never Allow), so Allow and Deny are in view (G8).
  const jumpToAsk = () => {
    const card = article.current?.querySelector<HTMLElement>(".agent-request");
    if (!card) return;
    // "nearest": a card already in view leaves the page at its top, the title clear of the menu pill.
    card.scrollIntoView({ block: "nearest" });
    card.focus({ preventScroll: true });
  };
  // A waiting job opens on its ask, once its steps are in.
  useEffect(() => {
    if (steps === null || job.asks.length === 0 || jumped.current === job.id) return;
    jumped.current = job.id;
    requestAnimationFrame(jumpToAsk);
  }, [steps, job.asks.length, job.id]);

  // A job opens at its top, whatever the list's scroll was, with focus on its title (keyboard and
  // screen readers start there); the focus itself scrolls nothing.
  useEffect(() => {
    let el: HTMLElement | null = heading.current?.parentElement ?? null;
    while (el) {
      if (el.scrollTop > 0) el.scrollTop = 0;
      el = el.parentElement;
    }
    heading.current?.focus({ preventScroll: true });
  }, [job.id]);

  // Read the steps on open, and again on each Step event for this job only: another job's event
  // must not change what this one watches.
  const [tick, setTick] = useState(0);
  useEffect(() => {
    if (stepTick && stepTick.job === job.id) setTick(stepTick.n);
  }, [stepTick, job.id]);
  useEffect(() => {
    let live = true;
    void jobSteps(job.id).then((r) => {
      if (!live) return;
      // A failed read says so, with Try again; it never reads as "no steps" (VC L2).
      if (r.status !== "ok") return setStepsFailed(String(r.error));
      setStepsFailed(null);
      // F6: BrowserOS's untrusted-content markers are for the model; the timeline shows the page's words.
      setSteps(Array.isArray(r.data) ? r.data.map(cleanStep) : []);
    });
    return () => {
      live = false;
    };
  }, [job.id, tick, stepsTry]);

  // A finished job opened for the first time leaves the badge.
  useEffect(() => {
    if (seenSent.current || job.seen !== false || isLive(job.status)) return;
    seenSent.current = true;
    void jobSeen(job.id);
  }, [job.id, job.seen, job.status]);

  // d195: Stop for a job that isn't responding; a failed stop says so and can be tried again.
  const [stopping, setStopping] = useState(false);
  const [stopError, setStopError] = useState<string | null>(null);
  const stopIt = async () => {
    setStopping(true);
    setStopError(null);
    const r = await jobStop(job.id);
    setStopping(false);
    if (r.status !== "ok") setStopError(t("agent.jobs.stopFailed", { error: r.error }));
  };

  // A failed answer keeps Continue and Stop, so it can be tried again.
  const answerCeiling = async (go: boolean) => {
    setAnswering(true);
    const r = await jobContinue(job.id, go);
    setAnswering(false);
    setAnswer(
      r.status === "ok"
        ? { ok: true, text: go ? t("agent.jobs.continued") : t("agent.jobs.stopped") }
        : { ok: false, text: t("agent.jobs.continueFailed", { error: r.error }) },
    );
  };

  const models = job.models ?? [];
  const routeAt = steps ? steps.findIndex((s) => s.kind === "route") : -1;
  const ms =
    job.started_at && !Number.isNaN(Date.parse(job.started_at))
      ? (job.ended_at ? Date.parse(job.ended_at) : Date.now()) - Date.parse(job.started_at)
      : null;
  const said = job.source === "typed" ? "typed" : job.source === "schedule" ? "scheduled" : "said";
  const live = isLive(job.status);
  const oldLines = (log ?? []).filter((l) => l.job === job.id);
  // Each ask's card goes at its own approval step (request_id), else the last waiting one; an ask with
  // no step to sit at goes at the end, so none is ever hidden.
  const placed = placeAsks(steps ?? [], job.asks);
  // Folded to the last three, and older quiet steps only: nothing that asked, waited, was refused or
  // failed, no step holding a card that asks, and never the agent's own lines.
  const folded = (s: JobStep, i: number) =>
    !whole && !all && i < (steps?.length ?? 0) - SHOWN_STEPS && !placed.at.has(i) && s.kind !== "text" && isQuietStep(s);
  const cards = (list: RequestRow[], inStep = false) => <ul className="agent-list">{list.map((a) => renderAsk(a, inStep))}</ul>;
  // An ask with no rule of its own gives its step's reason, on the card.
  const withRule = (list: RequestRow[], rule: string | undefined) => list.map((a) => ({ ...a, rule: a.rule ?? rule ?? null }));
  const asksAtEnd = placed.rest.length > 0 && (
    <section className="aj-waiting-end" aria-label={t("agent.jobs.waitingHere")}>
      <h3 className="agent-subhead">{t("agent.jobs.waitingHere")}</h3>
      {cards(placed.rest)}
    </section>
  );

  return (
    <article ref={article} className="aj-detail" data-testid="job-detail" aria-labelledby="aj-title">
      <BackButton onClick={onBack} />
      <header className="aj-detail__head">
        <span className="aj-detail__row">
          <StatusTag status={job.status} spent={job.cost_usd} />
          <StopAll active={live} />
        </span>
        {/* vc-hunt-L30: an open job is the whole page, so its title is the page's h1. */}
        <h1 id="aj-title" ref={heading} tabIndex={-1} className="aj-detail__title" dir="auto">
          {job.text}
        </h1>
      </header>

      <section className="aj-result" data-status={job.status} data-testid="job-result" aria-label={t("agent.jobs.result")}>
        {job.asks.length > 0 ? (
          <p className="aj-result__pending">
            <button type="button" className="agent-link aj-jump" onClick={jumpToAsk}>
              {t("agent.jobs.waitingBelow")}
            </button>
          </p>
        ) : job.status === "not_responding" ? (
          // d195: nothing fails on a timer; the user can stop it, and the core makes the stop hold.
          <div className="aj-ceiling" data-testid="job-not-responding">
            <p className="aj-result__text">{t("agent.jobs.status.not_responding")}</p>
            <p className="aj-result__note">{t("agent.jobs.notRespondingNote")}</p>
            {stopError && (
              <p className="aj-result__note" role="alert">
                {stopError}
              </p>
            )}
            <div className="aj-decide">
              <button type="button" className="w-btn w-btn--secondary" disabled={stopping} onClick={() => void stopIt()}>
                {t("agent.jobs.stop")}
              </button>
            </div>
          </div>
        ) : job.status === "ceiling" ? (
          <div className="aj-ceiling">
            <p className="aj-result__text">{t("agent.jobs.ceiling", { spent: formatUsd(job.cost_usd, i18n.language) })}</p>
            <p className="aj-result__note">{t("agent.jobs.ceilingNote")}</p>
            {answer?.ok ? (
              <p className="aj-result__note" role="status">
                {answer.text}
              </p>
            ) : (
              <>
                {answer && (
                  <p className="aj-result__note" role="alert">
                    {answer.text}
                  </p>
                )}
                <div className="aj-decide">
                  <button type="button" className="w-btn w-btn--secondary" disabled={answering} onClick={() => void answerCeiling(false)}>
                    {t("agent.jobs.stop")}
                  </button>
                  <button
                    type="button"
                    className="w-btn w-btn--primary"
                    disabled={answering}
                    onClick={() => void answerCeiling(true)}
                  >
                    {t("agent.jobs.continue")}
                  </button>
                </div>
              </>
            )}
          </div>
        ) : job.headline ? (
          <>
            {/* F1 follow-up (Agent AI): "declined" is the user's no with nothing done after it, even when
                the model wrote an answer. The box says Declined and why, neutral; the answer goes under. */}
            {job.status === "declined" ? (
              <>
                <p className="aj-result__label">{t("agent.jobs.status.declined")}</p>
                <p className="aj-result__note">{t("agent.jobs.declinedNote")}</p>
              </>
            ) : (
              <p className="aj-result__label">{t("agent.jobs.result")}</p>
            )}
            {/* F7: the answer's markdown, a safe subset (AnswerMarkdown). */}
            <div className="aj-result__text aj-md" dir="auto">
              <AnswerMarkdown text={job.headline} />
            </div>
          </>
        ) : (
          <>
            <p className="aj-result__pending">
              {live ? <Loader size={14} className="aj-spin" aria-hidden /> : null}
              {live ? t("agent.jobs.stillWorking") : job.status === "declined" ? t("agent.jobs.declinedNote") : t("agent.jobs.noResult")}
            </p>
            {live && <LiveStep steps={steps ?? []} />}
          </>
        )}
      </section>

      {job.can_reply && !live && <ReplyBox job={job.id} onSent={onReplied} />}

      <dl className="aj-facts">
        {/* What you asked, when the job's request is known (a job known only by its ask has none). */}
        {job.source && (
          <>
            <dt>{t(`agent.jobs.you.${said}`)}</dt>
            <dd>
              <span dir="auto">“{job.text}”</span>
              <span className="aj-facts__soft">
                <Source source={job.source} />
                <time dateTime={job.created_at}>{when(job.created_at)}</time>
              </span>
            </dd>
          </>
        )}
        <dt>{t("agent.jobs.run")}</dt>
        <dd data-testid="job-run" className="aj-run">
          {models.length > 0 && (
            <span>
              {models.map(modelName).join(" → ")}
              {models.length > 1 && routeAt >= 0 ? ` ${t("agent.jobs.atStep", { n: routeAt + 1 })}` : ""}
            </span>
          )}
          {ms !== null && (
            <span className="aj-num">
              {formatDuration(ms)}
              {live ? ` ${t("agent.jobs.soFar")}` : ""}
            </span>
          )}
          {(job.input_tokens ?? 0) + (job.output_tokens ?? 0) > 0 && (
            <span className="aj-num">
              {t("agent.jobs.tokens", { input: formatTokens(job.input_tokens ?? 0), output: formatTokens(job.output_tokens ?? 0) })}
            </span>
          )}
          <span className="aj-num aj-run__cost">{formatUsd(job.cost_usd, i18n.language)}</span>
        </dd>
      </dl>

      {stepsFailed && <LoadError title={t("agent.load.steps")} error={stepsFailed} onRetry={() => setStepsTry((n) => n + 1)} />}
      {!steps ? (
        stepsFailed ? (
          asksAtEnd
        ) : (
          <Skeleton />
        )
      ) : steps.length === 0 ? (
        <>
          <section className="aj-old" aria-label={t("agent.jobs.oldLines")}>
            <h3 className="agent-subhead">{t("agent.jobs.oldLines")}</h3>
            {oldLines.length > 0 ? <Activity rows={oldLines} /> : <p className="aj-none">{t("agent.jobs.noSteps")}</p>}
          </section>
          {asksAtEnd}
        </>
      ) : (
        <>
          <div className="aj-timeline__bar">
            <h3 className="agent-subhead">{t("agent.jobs.everyStep", { count: steps.length })}</h3>
            <button type="button" className="agent-link" aria-pressed={all} onClick={() => setAll((a) => !a)}>
              {all ? t("agent.jobs.foldAll") : t("agent.jobs.expandAll")}
            </button>
          </div>
          {steps.some(folded) && (
            <button type="button" className="agent-link aj-timeline__more" onClick={() => setWhole(true)}>
              {t("agent.jobs.showSteps")}
            </button>
          )}
          <ol className="aj-timeline" data-testid="job-steps">
            {steps.map((s, i) =>
              folded(s, i) ? null : (
              <StepRow
                key={`${s.seq}-${i}`}
                step={s}
                all={all}
                live={isLive(job.status) && i === steps.length - 1}
                asks={placed.at.has(i) ? cards(withRule(placed.at.get(i)!, s.decided?.rule), true) : undefined}
                askRules={placed.at.has(i) ? withRule(placed.at.get(i)!, s.decided?.rule).map((a) => a.rule) : undefined}
              />
              ),
            )}
          </ol>
          {asksAtEnd}
          {steps.some((s) => s.kind === "reasoning") && (
            <p className="aj-footnote">
              <BrainCircuit size={13} aria-hidden /> {t("agent.jobs.reasoningNote")}
            </p>
          )}
        </>
      )}
      <JobLessons job={job.id} at={`${job.status}:${tick}`} />
    </article>
  );
}

/** How many steps a job shows before "Show all steps". */
const SHOWN_STEPS = 3;

// Decision 79: read_only_script is gone (every page script asks); an older step under it gets the
// plain line, since a script can have read, changed or sent anything.
const AUTO_RULES = new Set(["opening_page", "reversible_click", "reversible_typing", "reading", "whisper", "dashboard"]);
// Reasoning opens on its first 6 lines (decision 70); past about this many characters it folds.
const LONG_REASONING = 480;

// Exported for its DOM test (stepRow.dom.test.tsx).
/** What a running job is doing now: the latest line, and that its last step didn't work. */
export function LiveStep({ steps }: { steps: readonly JobStep[] }) {
  const { t } = useTranslation();
  const { words, failed, after } = liveStep(steps);
  const mark = failed && (
    <p className="aj-now-failed">
      <CircleAlert size={14} aria-hidden />
      {t("agent.quick.stepFailed")}
    </p>
  );
  // In the order they happened: the mark above a line said before the step would read as what comes next.
  return (
    <>
      {!after && mark}
      {words && (
        <p className="aj-now" dir="auto">
          <Isolated text={words} />
        </p>
      )}
      {after && mark}
    </>
  );
}

export function StepRow({
  step: s,
  all,
  asks,
  askRules,
  live,
}: {
  step: JobStep;
  all: boolean;
  asks?: ReactNode;
  /** The rules of the cards placed here: a card that says the same reason as the step says it alone. */
  askRules?: (string | null)[];
  /** The step happening now: its stop on the line shows flare. */
  live?: boolean;
}) {
  const { t, i18n } = useTranslation();
  const when = (iso: string) =>
    Number.isNaN(Date.parse(iso))
      ? ""
      : new Intl.DateTimeFormat(i18n.language, { hour: "numeric", minute: "2-digit", second: "2-digit" }).format(new Date(iso));
  const [own, setOwn] = useState<boolean | null>(null);
  const openNow = own ?? all;
  const toggle = () => setOwn(!openNow);
  const tokens =
    s.input_tokens + s.output_tokens > 0 ? (
      <span className="aj-tokens aj-num">
        {t("agent.jobs.tokens", { input: s.input_tokens.toLocaleString(i18n.language), output: s.output_tokens.toLocaleString(i18n.language) })}
        {" · "}
        {formatUsd(s.cost_usd, i18n.language)}
      </span>
    ) : null;
  const model = s.model ? <span className="aj-step__meta">{modelName(s.model)}</span> : null;
  const head = (title: ReactNode, extra?: ReactNode) => (
    <div className="aj-step__head">
      <span className="aj-step__body">
        {/* The line gives the order and most steps need no mark; trouble keeps one beside its words. */}
        {(s.kind === "error" || s.status === "error") && (
          <span className="aj-step__icon">
            <CircleAlert size={14} role="img" aria-label={t("agent.jobs.didNotWork")} />
          </span>
        )}
        {title}
        {extra}
      </span>
      <time className="aj-step__at aj-num" dateTime={s.at}>
        {when(s.at)}
      </time>
    </div>
  );

  if (s.kind === "reasoning" || s.kind === "text" || s.kind === "answer") {
    const text =
      s.kind === "reasoning" ? s.thinking : s.kind === "answer" ? (s.result_full ?? s.result_summary ?? s.title) : (s.result_full ?? s.result_summary ?? s.title);
    const label = s.kind === "reasoning" ? t("agent.jobs.kind.reasoning") : s.kind === "text" ? t("agent.jobs.kind.text") : t("agent.jobs.kind.answer");
    const long = s.kind === "reasoning" && !!text && text.length > LONG_REASONING;
    return (
      <li className="aj-step" data-live={live || undefined} data-kind={s.kind}>
        {head(<span className="aj-step__title">{label}</span>, model)}
        <div className="aj-step__box">
          {s.kind === "answer" && text ? (
            // F7: the answer's markdown, a safe subset (AnswerMarkdown).
            <div className="aj-step__prose aj-md" dir="auto">
              <AnswerMarkdown text={text} />
            </div>
          ) : (
            <p className="aj-step__prose" data-clamped={(long && !openNow) || undefined} dir="auto">
              {text ?? t("agent.jobs.noReasoning")}
            </p>
          )}
        </div>
        {(long || (openNow && tokens)) && (
          <div className="aj-step__actions">
            {long && (
              <button type="button" className="agent-link" aria-expanded={openNow} onClick={toggle}>
                {openNow ? t("agent.jobs.less") : t("agent.jobs.more")}
              </button>
            )}
            {openNow && tokens}
          </div>
        )}
      </li>
    );
  }

  if (s.kind === "route")
    return (
      <li className="aj-step" data-live={live || undefined} data-kind="route">
        {head(<span className="aj-step__title aj-step__title--plain">{s.title}</span>)}
      </li>
    );

  if (s.kind === "approval") {
    const why = ruleWords(s.decided?.rule ?? null, t);
    const answered = s.status === "approved" || s.status === "denied";
    return (
      <li className="aj-step" data-live={live || undefined} data-kind="approval" data-status={s.status}>
        {/* F2: the effect said once: the core's own "Wants to:" and any raw arguments (shown in the
            card's detail) are dropped from the line. */}
        {head(
          <span className="aj-step__title" dir="auto">
            <Framed line={t("agent.jobs.wantsTo", { what: HOLE })} what={effectLine(s.title, s.input)} />
          </span>,
        )}
        {/* #12 live test: when the ask's card here gives the same reason, the card says it; said once. */}
        {why && !(asks && !answered && askRules?.some((r) => ruleWords(r, t) === why)) && <p className="aj-why">{why}</p>}
        {answered ? (
          <p className="aj-answer" data-allowed={s.status === "approved"}>
            {s.status === "approved" ? <Check size={14} aria-hidden /> : <X size={14} aria-hidden />}
            {s.answered_by === "stop_all"
              ? t("agent.jobs.deniedByStopAll")
              : s.answered_by === "schedule" // d186 (a-H2 (b)): the user denied nothing.
                ? t("agent.jobs.deniedBySchedule")
                : s.answered_by === "stop" // d195: the user stopped the job itself.
                ? t("agent.jobs.deniedByStop")
                : s.status === "approved"
                ? t("agent.jobs.youApproved")
                : t("agent.jobs.youDenied")}
            {s.answered_at && <span className="aj-num"> · {when(s.answered_at)}</span>}
          </p>
        ) : asks ? (
          <div className="aj-step__ask">{asks}</div>
        ) : (
          <p className="aj-answer aj-answer--waiting">
            <AlertTriangle size={14} aria-hidden /> {t("agent.jobs.waitingHere")}
          </p>
        )}
      </li>
    );
  }

  // A tool call, a screenshot, an error, or a kind this UI doesn't know: its title, how it went, and
  // what went in and came out, folded.
  const auto = s.decided?.auto ? s.decided.rule : null;
  const failed = s.kind === "error" || s.status === "error";
  return (
    <li className="aj-step" data-live={live || undefined} data-kind={s.kind === "error" ? "error" : "tool"} data-failed={failed || undefined}>
      {head(
        <span className="aj-step__title" dir="auto">
          {s.title}
        </span>,
        <>
          {auto && <span className="aj-auto">{t("agent.jobs.onItsOwn")}</span>}
          {/* F5: the wait for the user's yes, apart from the tool's own time. */}
          {!!s.wait_ms && <span className="aj-step__meta aj-num">{t("agent.jobs.waited", { time: formatDuration(s.wait_ms) })}</span>}
          {s.duration_ms !== null && <span className="aj-step__meta aj-num">{formatDuration(s.duration_ms)}</span>}
          {!failed && s.status === "ok" && <Check className="aj-ok" size={14} aria-label={t("agent.jobs.worked")} />}
        </>,
      )}
      {auto && <p className="aj-why">{t(`agent.jobs.auto.${AUTO_RULES.has(auto) ? auto : "other"}`)}</p>}
      {/* Design pass 17: only a step with more to show (its input or full result) unfolds; a one-line
          result is just that line. */}
      {s.input || s.result_full ? (
        <button type="button" className="aj-fold" aria-expanded={openNow} onClick={toggle}>
          <ChevronRight size={13} aria-hidden className="aj-fold__chev" />
          <span dir="auto">{s.result_summary ?? t("agent.jobs.details")}</span>
        </button>
      ) : (
        s.result_summary && (
          <p className="aj-step__result" dir="auto">
            {s.result_summary}
          </p>
        )
      )}
      {openNow && (s.input || s.result_full) && (
        <div className="aj-io">
          {s.input && (
            <>
              <p className="aj-io__label">{t("agent.jobs.input")}</p>
              <pre className="aj-io__code" dir="ltr">
                {s.input}
              </pre>
            </>
          )}
          {s.result_full && (
            <>
              <p className="aj-io__label">{t("agent.jobs.resultFull")}</p>
              <pre className="aj-io__code" dir="auto">
                {s.result_full}
              </pre>
            </>
          )}
          {tokens}
        </div>
      )}
    </li>
  );
}
