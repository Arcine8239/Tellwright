import { useCallback, useEffect, useRef, useState, type FormEvent, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { ArrowUp } from "lucide-react";
import {
  commands,
  type AgentJobs,
  type LogRow,
  type RequestRow,
} from "@/bindings";
import { listen } from "@tauri-apps/api/event";
import { registerChatOpener, registerJobOpener, takeParkedChat, takeParkedJob, useAgentState, type AgentState } from "./state";
import { Shortcuts } from "./Shortcuts";
import { Lessons } from "./Lessons";
import { Jobs } from "./Jobs";
import { ChatPage } from "./chat/ChatPage";
import { Empty, LoadError, Skeleton } from "./parts";
import { cleanSummary } from "./text";
import { ruleWords, toolLabel } from "./logWords";
import { StopAll } from "./StopAll";
import { DailySpend } from "./DailySpend";
import { registerNewChat } from "@/components/shell/newChat";
import { readScript, readTarget, showsSummary } from "./target";
import { ScriptLine } from "./RequestScript";
import { ScheduleDelete } from "./ScheduleDelete";
import { BrowserSetting, MissedNotices, WakeSetting } from "./WakeControls";
import { readMissed, runsLineKey, wakeGet, type Missed } from "./wake";
import { TargetLine } from "./RequestTarget";
import { describeEvery, formatUsd, nextRunLabel } from "./scheduleText";
import { jobsWithAsks, needsYou, isLive } from "./jobModel";
import { readFirstGate } from "./readFirst";
import { effectLine } from "./effectLine";
import { Isolated } from "./Isolated";
import { SaveCard } from "./chat/SaveCard";
import { saveCardProps } from "./chat/chatModel";
import { MAX_JOB_CHARS, jobLength } from "./jobLimit";
import { Line } from "../design/line/Line";
import { Signature, PenTitle } from "../design/primitives";
import { Character } from "./Character";
import { needsAnswer } from "./mood";
import { still } from "../design/motion";

// t6-31 (decision 70): Requests and Activity fold into Jobs; approvals live in their job.
// chat-7: Chat is first in the row; the page still opens on Jobs until all of chat is merged.
type Tab = "chat" | "jobs" | "scheduled" | "shortcuts" | "lessons";
const TABS: Tab[] = ["chat", "jobs", "scheduled", "shortcuts", "lessons"];

// Summaries past this many characters start clamped, with a Show all toggle.
const LONG_SUMMARY = 180;

/** "5 minutes ago" or "in 1 hour", in the app's language. */
function useRelative() {
  const { i18n } = useTranslation();
  return (iso: string) => {
    const s = (Date.parse(iso) - Date.now()) / 1000;
    if (Number.isNaN(s)) return "";
    const rtf = new Intl.RelativeTimeFormat(i18n.language, { numeric: "auto" });
    const a = Math.abs(s);
    if (a < 60) return rtf.format(Math.round(s), "second");
    if (a < 3600) return rtf.format(Math.round(s / 60), "minute");
    if (a < 86400) return rtf.format(Math.round(s / 3600), "hour");
    return rtf.format(Math.round(s / 86400), "day");
  };
}

/** The agent panel: what waits for the user's OK, what the agent did, what is scheduled. */
/** `program` stands under the title: the download of the agent's program. While it is needed, `quiet`
 *  keeps work mode's button from outshouting it. */
export function AgentPanel({ program, quiet }: { program?: ReactNode; quiet?: boolean } = {}) {
  const { t } = useTranslation();
  const [tab, setTab] = useState<Tab>("jobs");
  // The command bar's "New agent chat". It is heard here, not in the chat page: the page opens on
  // Jobs, so the chat page isn't there yet to hear it.
  const [newChat, setNewChat] = useState(false);
  useEffect(
    () =>
      registerNewChat(() => {
        setTab("chat");
        setNewChat(true);
      }),
    [],
  );
  // The open job (t6-31): its detail is the whole page, as in the approved mockup.
  const [openJob, setOpenJob] = useState<string | null>(null);
  // VC batch 6 M26: back from a job's view, focus goes to its row in the list (the detail and its
  // Back button are gone), else to the Jobs tab, never to the body.
  const lastOpen = useRef<string | null>(null);
  useEffect(() => {
    const was = lastOpen.current;
    lastOpen.current = openJob;
    if (!was || openJob) return;
    const row = [...document.querySelectorAll<HTMLElement>("[data-testid^='job-row-']")].find(
      (r) => r.dataset.testid === `job-row-${was}`,
    );
    (row ?? document.getElementById("agent-tab-jobs"))?.focus();
  }, [openJob]);

  // A job asked for (t6-31: a notice, the open-panel event): one parked while the app switched here
  // opens on mount (taken in an effect, not a state initializer, which StrictMode calls twice); while
  // this page is mounted, asked-for jobs open here directly.
  useEffect(() => {
    const open = (job: string) => {
      setTab("jobs");
      setOpenJob(job);
    };
    const parked = takeParkedJob();
    if (parked) open(parked);
    return registerJobOpener(open);
  }, []);
  // A chat asked for from the icon's quick select, parked or live, as a job is above.
  const [openThread, setOpenThread] = useState<string | null | undefined>(undefined);
  useEffect(() => {
    const open = (thread: string | null) => {
      setTab("chat");
      setOpenJob(null);
      setOpenThread(thread);
    };
    const parked = takeParkedChat();
    if (parked) open(parked.thread);
    return registerChatOpener(open);
  }, []);
  // The last Step event (t6-31): the open job reads its steps again when it is this job's.
  const [stepTick, setStepTick] = useState<{ job: string; n: number } | null>(null);
  // chat-7: the chat also reads again at a job's end, which sends Log and no Step.
  const [chatTick, setChatTick] = useState<{ job: string; n: number } | null>(null);
  const ticks = useRef(0);
  const [keyMissing, setKeyMissing] = useState(false);
  const [turnOnError, setTurnOnError] = useState<string | null>(null);
  const [requests, setRequests] = useState<RequestRow[] | null>(null);
  const [log, setLog] = useState<LogRow[] | null>(null);
  const [jobs, setJobs] = useState<AgentJobs | null>(null);
  // t6-30 (decision 66): runs missed while Whisper was off, and whether jobs run with work mode off.
  const [missed, setMissed] = useState<Missed[]>([]);
  const [wake, setWake] = useState<boolean | null>(null);
  // A failed load is shown as such with a retry, never as an empty list.
  const [failed, setFailed] = useState<Partial<Record<"requests" | "log" | "jobs", string>>>({});
  const fail = (key: "requests" | "log" | "jobs", error: string | null) =>
    setFailed((f) => ({ ...f, [key]: error ?? undefined }));

  const loadRequests = useCallback(async () => {
    const r = await commands.agentRequestsList().catch((e) => ({ status: "error" as const, error: String(e) }));
    fail("requests", r.status === "error" ? String(r.error) : null);
    if (r.status === "ok") setRequests(Array.isArray(r.data) ? r.data : []);
  }, []);
  const loadLog = useCallback(async () => {
    const r = await commands.agentLog(100).catch((e) => ({ status: "error" as const, error: String(e) }));
    fail("log", r.status === "error" ? String(r.error) : null);
    if (r.status === "ok") setLog(Array.isArray(r.data) ? r.data : []);
  }, []);
  const loadJobs = useCallback(async () => {
    const r = await commands.agentJobsList().catch((e) => ({ status: "error" as const, error: String(e) }));
    fail("jobs", r.status === "error" ? String(r.error) : null);
    if (r.status !== "ok") return;
    const d = r.data;
    setMissed(readMissed(d));
    setJobs({
      schedules: Array.isArray(d?.schedules) ? d.schedules : [],
      jobs: Array.isArray(d?.jobs) ? d.jobs : [],
      spent_usd: typeof d?.spent_usd === "number" ? d.spent_usd : 0,
      missed: Array.isArray(d?.missed) ? d.missed : [],
      spent_today_usd: typeof d?.spent_today_usd === "number" ? d.spent_today_usd : 0,
      spend_cap_usd: typeof d?.spend_cap_usd === "number" ? d.spend_cap_usd : 5,
    });
  }, []);

  const [agent, rereadAgent] = useAgentState((type, payload) => {
    if (type === "State" || type === "Request") void loadRequests();
    if (type === "Log") void loadLog();
    if (type === "State") void loadJobs();
    if (type === "Step" && payload.job) {
      setStepTick({ job: payload.job, n: Date.now() });
      void loadJobs();
    }
    if ((type === "Step" || type === "Log") && payload.job) setChatTick({ job: payload.job, n: ++ticks.current });
  });

  useEffect(() => {
    void loadRequests();
    void loadLog();
    void loadJobs();
  }, [loadRequests, loadLog, loadJobs]);

  useEffect(() => {
    void wakeGet().then((r) => setWake(r.status === "ok" && typeof r.data === "boolean" ? r.data : null));
  }, []);

  // Only a plain "no" blocks the chat: a failed read leaves it to the send to say what is wrong.
  useEffect(() => {
    void commands
      .agentKeyPresent()
      .then((r) => setKeyMissing(r.status === "ok" && r.data === false))
      .catch(() => {});
  }, []);
  const chatBlocked = keyMissing ? "noKey" : agent && !agent.unreachable && agent.state === "off" ? "workOff" : undefined;
  const turnOnForChat = async () => {
    setTurnOnError(null);
    const r = await commands.workModeSet(true).catch((e) => ({ status: "error" as const, error: String(e) }));
    if (r.status === "error") setTurnOnError(String(r.error));
  };

  const onTabKey = (e: React.KeyboardEvent) => {
    const i = TABS.indexOf(tab);
    const next =
      e.key === "ArrowRight" ? i + 1 : e.key === "ArrowLeft" ? i - 1 : null;
    if (next === null) return;
    e.preventDefault();
    const to = TABS[(next + TABS.length) % TABS.length];
    setTab(to);
    document.getElementById(`agent-tab-${to}`)?.focus();
  };

  // Design pass 7: the Jobs tab counts the jobs that need you (an ask waiting, or a $2 pause), the
  // same group the list puts first; a job with two asks is still one job.
  const waiting = requests ? jobsWithAsks(jobs?.jobs ?? [], requests).filter((j) => needsYou(j.status)).length : 0;

  const renderAsk = (row: RequestRow, inStep?: boolean) => (
    <Request
      key={row.id}
      row={row}
      inStep={inStep}
      wake={wake}
      onDecided={(id) => {
        setRequests((rs) => rs?.filter((r) => r.id !== id) ?? null);
        void loadRequests();
      }}
    />
  );

  const jobsView = (
    <Jobs
      jobs={jobs}
      requests={failed.requests ? null : requests}
      log={log}
      failed={failed}
      onRetry={(what) => void (what === "requests" ? loadRequests() : what === "log" ? loadLog() : loadJobs())}
      stepTick={stepTick}
      open={openJob}
      onOpen={setOpenJob}
      renderAsk={renderAsk}
    />
  );

  // An open job is the whole page: back to Jobs at the top, then its result, run and timeline.
  if (tab === "jobs" && openJob)
    return (
      <section className="agent-panel" data-testid="route-agent" aria-label={t("agent.panel.title")}>
        {jobsView}
      </section>
    );

  return (
    <section
      className="agent-panel"
      data-testid="route-agent"
      aria-labelledby="agent-title"
    >
      <header className="agent-panel__head">
        <h1 id="agent-title" className="agent-panel__title">
          <PenTitle shape={1}>{t("agent.panel.title")}</PenTitle>
        </h1>
        <Status agent={agent} onRetry={rereadAgent} jobsNeedYou={requests ? waiting : null} quiet={quiet} />
        {/* Only while there is something to stop: a finished job waiting to be read is not that. */}
        <StopAll
          active={
            !!agent &&
            !agent.unreachable &&
            (agent.state === "busy" || (agent.state === "waiting" && needsAnswer(agent)) || !!jobs?.jobs.some((j) => isLive(j.status)))
          }
        />
      </header>

      {program}

      {/* The chat has its own box to type in. */}
      {tab !== "chat" && (
        <AskBox hero={tab === "jobs"} disabled={!agent || agent.state === "off" || !!agent.unreachable} unreachable={!!agent?.unreachable} />
      )}

      <MissedNotices rows={missed} onChanged={() => void loadJobs()} />

      <div
        role="tablist"
        aria-label={t("agent.panel.title")}
        className="w-tabs agent-tabs"
        onKeyDown={onTabKey}
      >
        {TABS.map((id) => (
          <button
            key={id}
            id={`agent-tab-${id}`}
            type="button"
            role="tab"
            aria-selected={tab === id}
            aria-controls={`agent-tabpanel-${id}`}
            tabIndex={tab === id ? 0 : -1}
            className="w-tab"
            onClick={() => setTab(id)}
          >
            {t(`agent.panel.tabs.${id}`)}
            {id === "jobs" && waiting > 0 && (
              <span className="agent-count">{waiting}</span>
            )}
          </button>
        ))}
      </div>

      <div
        role="tabpanel"
        id={`agent-tabpanel-${tab}`}
        aria-labelledby={`agent-tab-${tab}`}
        className="agent-tabpanel"
      >
        {tab === "chat" && (
          <>
            {turnOnError && (
              <p className="agent-error" role="alert">
                {t("agent.status.turnOnFailed", { error: turnOnError })}
              </p>
            )}
            <ChatPage
              requests={requests ?? []}
              renderAsk={renderAsk}
              stepTick={chatTick}
              blocked={chatBlocked}
              onTurnOnWork={() => void turnOnForChat()}
              newChat={newChat}
              onNewChatTaken={() => setNewChat(false)}
              openThread={openThread}
              onOpenTaken={() => setOpenThread(undefined)}
            />
          </>
        )}
        {tab === "jobs" && jobsView}
        {tab === "scheduled" &&
          (failed.jobs ? (
            <LoadError title={t("agent.load.scheduled")} error={failed.jobs} onRetry={() => void loadJobs()} />
          ) : (
            <Scheduled jobs={jobs} onChanged={() => void loadJobs()} wake={wake} onWake={setWake} />
          ))}
        {tab === "shortcuts" && <Shortcuts />}
        {tab === "lessons" && <Lessons />}
      </div>

      {/* Spending is one quiet line at the foot (today against the cap, the total against $50). */}
      <DailySpend today={jobs?.spent_today_usd} cap={jobs?.spend_cap_usd} total={jobs?.spent_usd} onChanged={() => void loadJobs()} />
    </section>
  );
}

export function Status({
  agent,
  onRetry,
  jobsNeedYou,
  quiet,
}: {
  agent: AgentState | null;
  onRetry: () => void;
  /** Jobs waiting on an ask or a $2 pause (the Jobs tab's count), once the lists are in. */
  jobsNeedYou: number | null;
  quiet?: boolean;
}) {
  const { t } = useTranslation();
  // Design pass 13: work mode off says so and offers to turn it on, right there. The State event
  // that follows updates the line; a refusal says why.
  const [turningOn, setTurningOn] = useState(false);
  const [turnOnError, setTurnOnError] = useState<string | null>(null);
  const turnOn = async () => {
    setTurningOn(true);
    setTurnOnError(null);
    const r = await commands.workModeSet(true).catch((e) => ({ status: "error" as const, error: String(e) }));
    setTurningOn(false);
    if (r.status === "error") setTurnOnError(r.error);
  };
  if (!agent)
    return <p className="agent-status" data-testid="agent-status" aria-busy />;
  const { state, badge, detail, unreachable } = agent;
  const text = unreachable
    ? // #16 O6: plain words only. The core's reason ("sidecar not running", "database: ...") stays
      // in the state, off the page.
      t("agent.status.unreachable")
    : state === "off"
      ? t("agent.status.off")
      : state === "error"
        ? t("agent.status.error", { detail: detail ?? "" })
        : state === "waiting"
          ? // Design pass 7, then #11 live test F4 (CoS): the jobs that need you, counted once. A job's
            // ask is its reason for needing you, not a second thing ("1 job needs you · 1 action waiting").
            jobsNeedYou !== null && jobsNeedYou > 0
            ? t("agent.status.jobsNeedYou", { count: jobsNeedYou })
            : t("agent.status.waiting", { count: badge })
          : state === "busy"
            ? t("agent.status.busy")
            : t("agent.status.idle");
  return (
    <p
      className="agent-status"
      data-testid="agent-status"
      data-state={state}
      role="status"
    >
      {/* The dot rides inside the words, so a long line that wraps keeps it on its first line. */}
      <span className="agent-status__text">
        <span className="agent-status__line" aria-hidden>
          <Line state={state === "busy" ? "thinking" : state === "error" || unreachable ? "error" : "idle"} label="" height={12} />
        </span>
        {text}
      </span>
      {unreachable && (
        <button type="button" className="w-btn w-btn--secondary w-btn--sm" onClick={onRetry}>
          {t("agent.load.retry")}
        </button>
      )}
      {state === "off" && !unreachable && (
        <button type="button" className={`w-btn w-btn--${quiet ? "secondary" : "primary"} w-btn--sm`} disabled={turningOn} onClick={() => void turnOn()}>
          {t("agent.status.turnOn")}
        </button>
      )}
      {turnOnError && (
        <span className="agent-error" role="alert">
          {t("agent.status.turnOnFailed", { error: turnOnError })}
        </span>
      )}
    </p>
  );
}

/** The ask box; on Jobs it is the page's hero, a yellow banner with the nib watching the words. */
function AskBox({ disabled, unreachable, hero }: { disabled: boolean; unreachable: boolean; hero: boolean }) {
  const { t } = useTranslation();
  const [text, setText] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [sending, setSending] = useState(false);

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    const job = text.trim();
    if (!job || sending) return;
    // d194: over the job limit nothing is sent and the words stay in the box.
    const chars = jobLength(job);
    if (chars > MAX_JOB_CHARS) {
      setError(t("agent.ask.tooLong", { chars: chars.toLocaleString("en-US") }));
      return;
    }
    setSending(true);
    // vc-hunt-L27: a binding that throws must not leave Send disabled for good.
    const r = await commands.agentJobSend(job).catch((e) => ({ status: "error" as const, error: String(e) }));
    setSending(false);
    if (r.status === "ok") {
      setText("");
      setError(null);
    } else setError(t("agent.ask.failed", { error: r.error }));
  };

  const form = (
    <form className="agent-ask" onSubmit={submit}>
      <input
        className="agent-ask__input"
        aria-label={t("agent.ask.label")}
        placeholder={
          // An agent that can't be reached is not "work mode off": turning it on would not help.
          t(unreachable ? "agent.ask.placeholderUnreachable" : disabled ? "agent.ask.placeholderOff" : "agent.ask.placeholder")
        }
        value={text}
        disabled={disabled}
        onChange={(e) => setText(e.target.value)}
        aria-describedby={error ? "agent-ask-error" : undefined}
      />
      <button
        type="submit"
        className="agent-ask__send"
        aria-label={t("agent.ask.send")}
        disabled={disabled || sending || !text.trim()}
      >
        <ArrowUp size={16} strokeWidth={2} aria-hidden />
      </button>
      {error && (
        <p id="agent-ask-error" className="agent-ask__error" role="alert">
          {error}
        </p>
      )}
    </form>
  );
  if (!hero) return form;
  return (
    <div className="agent-hero">
      <h2 className="agent-hero__title">{t("agent.ask.title")}</h2>
      {form}
      <span className="agent-hero__nib" data-typing={text ? true : undefined} aria-hidden>
        <Character mood={sending ? "work" : "idle"} />
      </span>
    </div>
  );
}

/** How long the written answer stays before the card leaves. */
const SIGNED_MS = 1500;

export function Request({
  row,
  inStep = false,
  wake,
  onDecided,
}: {
  row: RequestRow;
  /** At its approval step, whose title already says the effect: the card doesn't say it again (F2). */
  inStep?: boolean;
  wake: boolean | null;
  onDecided: (id: string) => void;
}) {
  const { t } = useTranslation();
  const ago = useRelative();
  const [full, setFull] = useState(false);
  // Once the whole action has been shown, Allow stays available even if it's folded again.
  const [seen, setSeen] = useState(false);
  const [signed, setSigned] = useState<boolean | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const { text: rawSummary, hadControls: summaryControls } = cleanSummary(row.summary);
  // RequestRow.detail (Agent AI): the full escaped action input, up to 20 kB. Feature-detected:
  // without it the summary is all there is. shortcut: drop the cast once the bindings carry it.
  const rawDetail = (row as RequestRow & { detail?: string | null }).detail;
  const detail = typeof rawDetail === "string" && rawDetail ? cleanSummary(rawDetail) : null;
  // F2 (#11 live test): the effect line without raw arguments the detail already shows.
  const summary = effectLine(rawSummary, detail?.text);
  // G12: the element, page and risk an element action names (Agent AI), feature-detected.
  const target = readTarget(row);
  // G15: a page script has its own line and its code shown (t6-27); it is always risky.
  const script = readScript(row);
  // t6-32: the rule that made it ask (RequestRow.rule, a stable id), in words. Every ask says one,
  // without a click: with no rule recorded, the plain one.
  const why = ruleWords(row.rule, t) ?? t("agent.rules.other");
  const risky = !!script || !!target?.risky;
  const hadControls = summaryControls || !!detail?.hadControls || !!target?.hadControls || !!script?.hadControls;
  // Design pass 3 (CoS ruling): a page script with its code shows the code block and one reason line;
  // its summary only repeats both, so it isn't shown. Show all still opens the whole action.
  // F2: nor at its approval step, whose title already says the effect once.
  const showSummary = showsSummary({ code: !!script?.code, inStep, length: summary.length });
  const long = showSummary && summary.length > LONG_SUMMARY;
  // An approval never hides what it approves (vf-63). Nothing on the card vouches for the action input
  // (the CoS's vc-dp-M1 ruling): a short input is shown on the card whole, every key and value, so
  // Allow is live at once (an unknown action included); a longer one, a clamped summary or capped code
  // waits for Show all.
  const { inline: inlineDetail, mustReadFirst: needsRead } = readFirstGate({
    detail: detail?.text ?? null,
    summaryClamped: long,
    codeCapped: !!script?.capped,
  });
  const mustRead = needsRead && !seen;
  const toggle = () => {
    setFull((f) => !f);
    setSeen(true);
  };

  // The answer written where the buttons were: set only once the core has taken it.
  const decide = async (allow: boolean) => {
    setBusy(true);
    // vc-hunt-L27: a binding that throws must not leave Allow and Deny disabled for good.
    const r = await commands
      .agentRequestDecide(row.id, allow)
      .catch((e) => ({ status: "error" as const, error: String(e) }));
    setBusy(false);
    if (r.status === "ok") {
      if (row.save || still()) onDecided(row.id);
      else {
        setSigned(allow);
        window.setTimeout(() => onDecided(row.id), SIGNED_MS);
      }
    }
    // A Save's error is the core's own sentence, as in the chat: the answer was taken, the write failed.
    else setError(row.save ? String(r.error) : t("agent.requests.failed", { error: r.error }));
  };

  // cl-hunt3-M2: a Save is the same exact card here as in the chat, with all it warns about.
  if (row.save)
    return (
      <li className="agent-request" tabIndex={-1} data-testid={`request-${row.id}`}>
        <SaveCard
          {...saveCardProps(row.save)}
          phase={error !== null ? "failed" : busy ? "saving" : "ask"}
          error={error ?? undefined}
          onAllow={() => void decide(true)}
          onCancel={() => void decide(false)}
          onDone={() => onDecided(row.id)}
        />
      </li>
    );

  return (
    <li
      className="agent-request"
      // t6-31: "Waiting for you below" moves focus here (never to Allow).
      tabIndex={-1}
      data-testid={`request-${row.id}`}
      data-stale={row.stale || undefined}
      data-risky={risky || undefined}
    >
      <div className="agent-request__meta">
        <span className="agent-chip" dir="auto">{toolLabel(row.tool, t)}</span>
        <time dateTime={row.created_at}>{ago(row.created_at)}</time>
        {risky && (
          <span className="agent-tag" data-tone="danger">
            {t("agent.requests.risky")}
          </span>
        )}
        {row.stale && (
          <span className="agent-tag" data-tone="warning">
            {t("agent.requests.stale")}
          </span>
        )}
      </div>
      {script ? <ScriptLine script={script} /> : target && <TargetLine target={target} />}
      <p className="agent-request__why" dir="auto">{why}</p>
      {showSummary && (
        <p className="agent-request__summary" dir="ltr" data-clamped={(long && !full) || undefined}>
          <Isolated text={summary} />
        </p>
      )}
      {/^(mcp__whisper__)?schedule_job$/.test(row.tool) && (
        <p className="agent-request__hint">{t(runsLineKey(wake))}</p>
      )}
      {detail && (full || inlineDetail) && (
        <pre
          className="agent-request__detail"
          data-inline={(inlineDetail && !full) || undefined}
          dir="ltr"
          tabIndex={0}
          aria-label={t("agent.requests.detailLabel")}
        >
          <Isolated text={detail.text} />
        </pre>
      )}
      {hadControls && (
        <p className="agent-tag" data-tone="warning">
          {t("agent.requests.bidiRemoved")}
        </p>
      )}
      {needsRead && (
        <button
          type="button"
          className="agent-link"
          aria-expanded={full}
          onClick={toggle}
        >
          {full ? t("agent.requests.showLess") : t("agent.requests.showAll")}
        </button>
      )}
      {error && (
        <p className="agent-error" role="alert" dir="auto">
          {error}
        </p>
      )}
      {mustRead && (
        <p id={`agent-read-${row.id}`} className="agent-request__hint">
          {t("agent.requests.readFirst")}
        </p>
      )}
      {signed !== null ? (
        <Signature label={t(signed ? "agent.requests.approved" : "agent.requests.declined")} declined={!signed} />
      ) : (
        <div className="agent-request__actions">
          <button
            type="button"
            className="w-btn w-btn--secondary"
            disabled={busy}
            onClick={() => decide(false)}
          >
            {t("agent.requests.deny")}
          </button>
          <button
            type="button"
            className="w-btn w-btn--primary"
            disabled={busy || mustRead}
            aria-describedby={mustRead ? `agent-read-${row.id}` : undefined}
            onClick={() => decide(true)}
          >
            {t("agent.requests.allow")}
          </button>
        </div>
      )}
    </li>
  );
}

/** The running total of what the agent has cost (t6-26 G7: the user's test budget is $50). */
function Scheduled({
  jobs,
  onChanged,
  wake,
  onWake,
}: {
  jobs: AgentJobs | null;
  onChanged: () => void;
  wake: boolean | null;
  onWake: (on: boolean) => void;
}) {
  const { t, i18n } = useTranslation();
  const ago = useRelative();
  // Repeating jobs the user deleted (t6-27 G13): gone at once, before the list is read again.
  const [gone, setGone] = useState<ReadonlySet<number>>(new Set());
  if (!jobs) return <Skeleton />;
  const runs = jobs.jobs.filter((j) => j.due_at);
  const schedules = jobs.schedules.filter((s) => !gone.has(s.id));
  if (schedules.length === 0 && runs.length === 0)
    return (
      <div className="agent-scheduled">
        <WakeSetting wake={wake} onWake={onWake} />
        <BrowserSetting />
        <Empty
          title={t("agent.scheduled.emptyTitle")}
          body={t("agent.scheduled.emptyBody")}
        />
      </div>
    );
  return (
    <div className="agent-scheduled">
      <WakeSetting wake={wake} onWake={onWake} />
      <BrowserSetting />
      {schedules.length > 0 && (
        <section aria-labelledby="agent-repeating">
          <h2 id="agent-repeating" className="agent-subhead">
            {t("agent.scheduled.repeating")}
          </h2>
          <p className="agent-scheduled__note">{t(runsLineKey(wake))}</p>
          <ul className="agent-list">
            {schedules.map((s) => (
              <li key={s.id} className="agent-row">
                <span className="agent-row__main">{s.text}</span>
                <span className="agent-row__meta">
                  {t("agent.scheduled.everyNext", {
                    every: describeEvery(s.every, t, i18n.language),
                    when: nextRunLabel(s.next_run, Date.now(), ago, t),
                  })}
                </span>
                <ScheduleDelete
                  id={s.id}
                  text={s.text}
                  onDeleted={() => {
                    setGone((g) => new Set(g).add(s.id));
                    onChanged();
                  }}
                />
              </li>
            ))}
          </ul>
        </section>
      )}
      {runs.length > 0 && (
        <section aria-labelledby="agent-runs">
          <h2 id="agent-runs" className="agent-subhead">
            {t("agent.scheduled.runs")}
          </h2>
          <ul className="agent-list">
            {runs.map((j) => (
              <li key={j.id} className="agent-row" data-testid={`job-${j.id}`}>
                <span className="agent-row__main">{j.text}</span>
                <span className="agent-row__meta">
                  {j.late && (
                    <span className="agent-tag" data-tone="warning">
                      {t("agent.scheduled.late")}
                    </span>
                  )}
                  {j.due_at &&
                    t("agent.scheduled.due", { when: ago(j.due_at) })}
                  {j.cost_usd > 0 &&
                    ` ${t("agent.spent.job", { amount: formatUsd(j.cost_usd, i18n.language) })}`}
                </span>
              </li>
            ))}
          </ul>
        </section>
      )}
    </div>
  );
}
