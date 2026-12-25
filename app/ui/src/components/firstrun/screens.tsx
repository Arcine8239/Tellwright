import { useElsewhere } from "@/app/dictation/elsewhere";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { Trans, useTranslation } from "react-i18next";
import { AlertTriangle, Check, Info, Minus } from "lucide-react";
import {
  Button,
  Glass,
  Kbd,
  Pulse,
  Segmented,
  Spinner,
  StatusDot,
  Switch,
} from "@/design/primitives";
import { Line } from "@/design/line/Line";
import type { ChipHue } from "@/design/primitives";
import { useSettings } from "@/hooks/useSettings";
import { useKeybinds } from "@/hooks/useKeybinds";
import { micLabel } from "@/lib/microphone";
import { IDLE_CHOICES, useFirstRun, type IdleChoice, type MicCheck, type TryState } from "./firstrunStore";
import { NavBar, Stage } from "./Stage";
import { callOptional, optionalCommand } from "./optionalCommands";
import { PlaceChoice } from "./PlaceChoice";
import { AgentKeyField } from "./AgentKeyField";
import { atAnthropic } from "@/components/settings/ai/logic";
import { DownloadModels } from "@/components/settings/ai/DownloadModels";
import { notHere, useAiConfig, type NotHere } from "@/components/settings/ai/place";
import { takeSteps, usePractice, type PracticeState } from "./practice";
import { describeError } from "@/overlay/errors";
import {
  useAgentKey,
  useKeybindRefused,
  useModels,
  useMicAccess,
  useMicMeter,
  useMicrophones,
  listenWorkMode,
  type WorkModeState,
  workModeStateOf,
  type AgentKey,
  type MicAccess,
  type ModelState,
  type PassModelState,
  type MicMeter,
} from "./useFirstRunBackend";

export interface StepProps {
  next: () => void;
  back: () => void;
}

const Tick = ({ tone }: { tone?: "warn" | "idle" }) => (
  <span className="fr-tick" data-tone={tone} aria-hidden="true">
    {tone === "warn" ? (
      <AlertTriangle size={14} strokeWidth={2.25} />
    ) : tone === "idle" ? (
      <Minus size={14} strokeWidth={2.5} />
    ) : (
      <Check size={14} strokeWidth={2.5} />
    )}
  </span>
);

const CALLOUT_ICONS = { warn: AlertTriangle, info: Info, ok: Check };
const Callout = ({ tone, children }: { tone: "warn" | "info" | "ok"; children: ReactNode }) => {
  const Icon = CALLOUT_ICONS[tone];
  return (
  <div className="fr-callout" data-tone={tone} role={tone === "warn" ? "alert" : undefined}>
    <Icon size={16} strokeWidth={1.75} aria-hidden="true" />
    <span>{children}</span>
  </div>
  );
};

/**
 * Windows refused the dictation keybind (vc-hunt-M15): the notice's title, what's wrong and how to fix
 * it, as an alert. Settings can't be reached until setup ends, so the fix is "after setup" (vb-fr-L1).
 */
function KeybindRefused() {
  const { t } = useTranslation();
  return (
    <Callout tone="warn">
      <strong style={{ display: "block" }}>{t("errors.keybindUnavailableTitle")}</strong>
      {t("firstrun.keybind.refused")}
    </Callout>
  );
}

/* 1 · Welcome */

/** The services these features send to, "" when they all run on this PC. */
function usePlaces(...features: string[]): string {
  const away = useElsewhere().filter((f) => features.length === 0 || features.includes(f.feature));
  return [...new Set(away.map((f) => f.runs_on.name))].join(", ");
}

/** The two features that send audio. */
const SPEECH = ["final_speech", "meeting_speech"] as const;

export function WelcomeStep({ next }: StepProps) {
  const { t } = useTranslation();
  const places = usePlaces(...SPEECH);
  // The line says hello once, then is still: an idle screen asks for no animation frames.
  const [laid, setLaid] = useState(false);
  useEffect(() => {
    const id = window.setTimeout(() => setLaid(true), 600);
    return () => window.clearTimeout(id);
  }, []);
  return (
    <Stage
      title={t("firstrun.welcome.title")}
      lede={places ? t("firstrun.welcome.ledeAway", { places }) : t("firstrun.welcome.lede")}
      actions={<NavBar next={next} nextLabel={t("firstrun.welcome.start")} hint={t("firstrun.welcome.time")} />}
    >
      {/* The line says hello: a voice that lies down flat, once, and then stays still. */}
      <Line state={laid ? "idle" : "writing"} level={0.85} height={72} label="" />
      {/* A still of dictation in another app: the pill over the box, words arriving. */}
      <div className="fr-desk" aria-hidden="true">
        <div className="w-input" style={{ height: "auto", minHeight: 88, padding: "14px 16px", outline: "2px solid var(--w-tide)", outlineOffset: 3 }}>
          {t("firstrun.welcome.sample")}
        </div>
        <div className="fr-pill-spot">
          <Glass className="fr-capsule">
            <div className="fr-pill">
              <span className="fr-pill-text">{t("firstrun.keybind.listening")}</span>
            </div>
            <Line state="idle" height={8} label="" />
          </Glass>
        </div>
      </div>
      <div className="fr-howto fr-howto--wide">
        <strong>{t("firstrun.welcome.dictateTitle")}</strong>
        <span>{t("firstrun.welcome.dictateBody")}</span>
        <strong>{t("firstrun.welcome.meetingsTitle")}</strong>
        <span>{t("firstrun.welcome.meetingsBody")}</span>
        <strong>{t("firstrun.welcome.agentTitle")}</strong>
        <span>{t("firstrun.welcome.agentBody")}</span>
      </div>
    </Stage>
  );
}

/* 2 · Microphone: a live level meter only (mic_level_start); no model, no work mode, nothing recorded */
function meterStatus(meter: MicMeter): { hue: ChipHue; key: string; live?: boolean } {
  if (meter.state === "unavailable") return { hue: "neutral", key: "unavailable" };
  if (meter.state === "starting") return { hue: "neutral", key: "starting" };
  if (meter.state === "failed") return { hue: "coral", key: "failed" };
  if (meter.hearing) return { hue: "foam", key: "hearing", live: true };
  if (meter.silent) return { hue: "amber", key: "silent" };
  return { hue: "neutral", key: "waiting" };
}

export function MicrophoneStep({ next, back }: StepProps) {
  const { t } = useTranslation();
  const { access, openSettings } = useMicAccess();
  const mics = useMicrophones({ watchWhileEmpty: true });
  // No microphone means nothing to test: the warning stands alone.
  const noMics = mics.devices?.length === 0;
  // The meter runs only while the mic is allowed, and restarts on the picked microphone. It waits
  // for the list, and never starts with none: that start fails and warns a second time (vc-dfresh-L1).
  const meter = useMicMeter(
    mics.selected,
    (access === "allowed" || access === "unknown") && mics.devices !== null && !noMics,
  );
  // What the meter found goes to All set (t9-vf-11b): heard, only silence, or couldn't open.
  // Each microphone starts untested, so mic A's "heard" never speaks for mic B (t9-vf-61).
  const setMicCheck = useFirstRun().setMicCheck;
  useEffect(() => {
    setMicCheck("untested");
  }, [mics.selected, setMicCheck]);
  // vc-hunt-M16: allowing the microphone in Windows takes "Open microphone settings" away; say so.
  const [granted, setGranted] = useState(false);
  const accessBefore = useRef(access);
  useEffect(() => {
    if (accessBefore.current === "blocked" && access === "allowed") setGranted(true);
    accessBefore.current = access;
  }, [access]);
  useEffect(() => {
    if (meter.hearing) setMicCheck("heard");
    else if (meter.state === "failed") setMicCheck("failed");
    else if (meter.silent) setMicCheck("silent");
  }, [meter.hearing, meter.state, meter.silent, setMicCheck]);

  if (access === "checking") {
    return (
      <Stage title={t("firstrun.mic.title")} actions={<NavBar back={back} next={next} nextDisabled />}>
        <div className="fr-waiting">
          <span aria-hidden="true">
            <Spinner label={t("firstrun.mic.checking")} />
          </span>
          {t("firstrun.mic.checking")}
        </div>
      </Stage>
    );
  }

  if (access === "blocked") {
    return (
      <Stage
        title={t("firstrun.mic.blockedTitle")}
        lede={t("firstrun.mic.blockedLede")}
        actions={
          <NavBar
            back={back}
            next={next}
            nextDisabled
            extra={
              <Button size="lg" onClick={next}>
                {t("firstrun.nav.skip")}
              </Button>
            }
          />
        }
      >
        <section className="fr-card" aria-label={t("firstrun.mic.accessLabel")}>
          <div className="fr-rows">
            <div className="fr-row">
              <Tick tone="warn" />
              <div className="fr-row-text">
                <strong>{t("firstrun.mic.blockedRow")}</strong>
                <span>{t("firstrun.mic.blockedWhere")}</span>
              </div>
              <Button variant="primary" onClick={openSettings}>
                {t("firstrun.mic.openSettings")}
              </Button>
            </div>
          </div>
          <ol className="fr-howsteps" style={{ borderTop: "1px solid var(--w-edge)" }}>
            <li>
              <span>
                <Trans i18nKey="firstrun.mic.blockedStep1" components={{ b: <strong /> }} />
              </span>
            </li>
            <li>
              <span>
                <Trans i18nKey="firstrun.mic.blockedStep2" components={{ b: <strong /> }} />
              </span>
            </li>
            <li>
              <span>{t("firstrun.mic.blockedStep3")}</span>
            </li>
          </ol>
        </section>
        <div className="fr-waiting" aria-live="polite">
          <span aria-hidden="true">
            <Spinner label={t("firstrun.mic.waiting")} />
          </span>
          {t("firstrun.mic.waiting")}
        </div>
      </Stage>
    );
  }

  const status = meterStatus(meter);
  const defaultName = mics.devices?.find((d) => d.is_default)?.name;
  // A long device name is cut off in the dropdown; its tooltip gives it in full (t6-vf-216).
  const micTitle =
    mics.devices === null
      ? undefined
      : (micLabel(mics.selected, mics.devices) ??
        (defaultName ? t("firstrun.mic.defaultNamed", { name: defaultName }) : t("firstrun.mic.default")));
  return (
    <Stage
      title={t("firstrun.mic.title")}
      lede={meter.state === "unavailable" ? t("firstrun.mic.ledeNoMeter") : t("firstrun.mic.lede")}
      announce={granted ? t("firstrun.mic.allowedAnnounce") : undefined}
      actions={<NavBar back={back} next={next} hint={meter.hearing || noMics ? undefined : t("firstrun.mic.hint")} />}
    >
      <section className="fr-card" aria-label={t("firstrun.mic.accessLabel")}>
        <div className="fr-rows">
          {access === "allowed" && (
            <div className="fr-row">
              <Tick />
              <div className="fr-row-text">
                <strong>{t("firstrun.mic.allowed")}</strong>
                <span>{t("firstrun.mic.allowedWhere")}</span>
              </div>
            </div>
          )}
          <div className="fr-row">
            <div className="fr-row-text">
              <label htmlFor="fr-mic">{t("firstrun.mic.pick")}</label>
              <span>{t("firstrun.mic.pickHint")}</span>
            </div>
            <select
              id="fr-mic"
              className="w-input fr-select"
              value={mics.selected}
              title={micTitle}
              disabled={mics.devices === null || mics.devices.length === 0}
              onChange={(e) => mics.choose(e.target.value)}
            >
              {mics.devices === null ? (
                <option value="">{t("firstrun.mic.loading")}</option>
              ) : (
                <>
                  <option value="">
                    {defaultName
                      ? t("firstrun.mic.defaultNamed", { name: defaultName })
                      : t("firstrun.mic.default")}
                  </option>
                  {mics.devices.map((d) => (
                    <option key={d.index} value={d.index}>
                      {d.name}
                    </option>
                  ))}
                </>
              )}
            </select>
          </div>
        </div>
      </section>
      {noMics && <Callout tone="warn">{t("firstrun.mic.none")}</Callout>}

      {!noMics && (
        <section className="fr-card" aria-label={t("firstrun.mic.testLabel")}>
          <div className="fr-meter">
            <div className="fr-meter__line">
              <Line state={meter.state === "live" ? "listening" : "idle"} values={meter.levels} height={40} label="" />
            </div>
            <span aria-live="polite">
              <StatusDot hue={status.hue} live={status.live}>
                {t(`firstrun.mic.status.${status.key}`)}
              </StatusDot>
            </span>
          </div>
          <p className="fr-meta" style={{ paddingBottom: 16 }}>
            {meter.state === "unavailable" ? t("firstrun.mic.meterLater") : t("firstrun.mic.nothingRecorded")}
          </p>
        </section>
      )}
      {meter.state === "failed" && <Callout tone="warn">{t("firstrun.mic.problem.failed")}</Callout>}
      {meter.state === "live" && meter.silent && <Callout tone="warn">{t("firstrun.mic.problem.silent")}</Callout>}
    </Stage>
  );
}

/* 3 · Keybind: shown, not tried; the first real dictation is on All set, once work mode is on */
export function KeybindStep({ next, back }: StepProps) {
  const { t } = useTranslation();
  const key = useKeybinds().dictation;
  // Until the core has said which key it is, the words stand where its caps would.
  const cap = key ? <Kbd keys={key} /> : <span className="fr-soft">{t("firstrun.yourKeyStart")}</span>;
  // While Windows refuses the keybind, say so first and promise no try at the end.
  const refused = useKeybindRefused();
  return (
    <Stage
      title={t("firstrun.keybind.title")}
      lede={t("firstrun.keybind.lede")}
      actions={<NavBar back={back} next={next} hint={t("firstrun.keybind.change")} />}
    >
      {refused && <KeybindRefused />}
      <div className="fr-howto">
        {cap}
        <span>
          <strong>{t("firstrun.keybind.startTitle")}</strong> {t("firstrun.keybind.startBody")}
        </span>
        <Kbd keys="Enter" />
        <span>
          <strong>{t("firstrun.keybind.acceptTitle")}</strong> {t("firstrun.keybind.acceptBody")}
        </span>
        {cap}
        <span>
          <strong>{t("firstrun.keybind.cancelTitle")}</strong> {t("firstrun.keybind.cancelBody")}
        </span>
      </div>
      {/* A still of the pill over a box in another app, words arriving before Enter. */}
      <div className="fr-desk" aria-hidden="true">
        <div className="w-input" style={{ height: "auto", minHeight: 88, padding: "14px 16px", outline: "2px solid var(--w-tide)", outlineOffset: 3 }}>
          <span className="fr-soft">{t("firstrun.keybind.practicePlaceholder")}</span>
        </div>
        <div className="fr-pill-spot">
          <Glass className="fr-capsule">
            <div className="fr-pill">
              <span className="fr-pill-text">{t("firstrun.keybind.sampleLive")}</span>
              <span className="fr-partial fr-pill-text">{t("firstrun.keybind.samplePartial")}</span>
            </div>
            <Line state="idle" height={8} label="" />
          </Glass>
        </div>
      </div>
      {!refused && <p className="fr-meta">{t("firstrun.keybind.tryAtEnd")}</p>}
    </Stage>
  );
}

/* 4 · Hey whisper (a worked example; the real thing runs in any app once setup ends) */
export function HeyStep({ next, back }: StepProps) {
  const { t } = useTranslation();
  return (
    <Stage title={t("firstrun.hey.title")} lede={t("firstrun.hey.lede")} actions={<NavBar back={back} next={next} />}>
      <ol className="fr-card fr-script" aria-label={t("firstrun.hey.exampleLabel")}>
        <li>
          <span className="fr-label">{t("firstrun.hey.youDictate")}</span>
          <Glass className="fr-capsule" style={{ justifySelf: "start", maxWidth: "100%" }}>
            <div className="fr-pill">
              <span className="fr-pill-text">{t("firstrun.hey.dictated")}</span>
            </div>
            <Line state="idle" height={8} label="" />
          </Glass>
        </li>
        <li>
          <span className="fr-label">{t("firstrun.hey.youAsk")}</span>
          <Glass className="fr-capsule" style={{ justifySelf: "start", maxWidth: "100%" }}>
            <div className="fr-pill">
              <span className="fr-ai-word">{t("firstrun.hey.wake")}</span>
              <span className="fr-pill-text">{t("firstrun.hey.request")}</span>
            </div>
            <Line state="idle" height={8} label="" />
          </Glass>
        </li>
        <li>
          <span className="fr-label">{t("firstrun.hey.whisperDrafts")}</span>
          <div style={{ display: "flex", flexDirection: "column", gap: 8, alignItems: "flex-start" }}>
            <Pulse hue="lilac" pulsing style={{ borderRadius: "var(--w-radius-md)" }}>
              <div className="fr-draft">{t("firstrun.hey.draft")}</div>
            </Pulse>
            <p className="fr-meta">{t("firstrun.hey.draftHint")}</p>
          </div>
        </li>
      </ol>
      <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
        <span className="fr-label" id="fr-tries">
          {t("firstrun.hey.triesLabel")}
        </span>
        <ul className="fr-tries" aria-labelledby="fr-tries">
          {(["shorter", "bullets", "email"] as const).map((k) => (
            <li key={k}>
              <mark>{t("firstrun.hey.wake")}</mark>
              {t(`firstrun.hey.try.${k}`)}
            </li>
          ))}
        </ul>
      </div>
    </Stage>
  );
}

/* 5 · Work mode */
export function WorkModeStep({ next, back }: StepProps) {
  const { t } = useTranslation();
  const { idle, set } = useFirstRun();
  const options = IDLE_CHOICES.map((value) => ({ value, label: t(`firstrun.workMode.idle.${value}`) }));
  return (
    <Stage title={t("firstrun.workMode.title")} lede={t("firstrun.workMode.lede")} actions={<NavBar back={back} next={next} />}>
      <div className="fr-states">
        <section className="fr-card fr-state" data-on="" aria-labelledby="fr-wm-on">
          <h2 id="fr-wm-on">
            <StatusDot hue="foam" live />
            {t("firstrun.workMode.onTitle")}
          </h2>
          <ul>
            <li>{t("firstrun.workMode.on1")}</li>
            <li>{t("firstrun.workMode.on2")}</li>
            <li>{t("firstrun.workMode.on3")}</li>
          </ul>
        </section>
        <section className="fr-card fr-state" aria-labelledby="fr-wm-off">
          <h2 id="fr-wm-off">
            <StatusDot hue="neutral" />
            {t("firstrun.workMode.offTitle")}
          </h2>
          <ul>
            <li>{t("firstrun.workMode.off1")}</li>
            <li>{t("firstrun.workMode.off2")}</li>
            <li>{t("firstrun.workMode.off3")}</li>
          </ul>
        </section>
      </div>
      <section className="fr-card">
        <div className="fr-rows">
          <div className="fr-row">
            <div className="fr-row-text">
              <strong>{t("firstrun.workMode.idleTitle")}</strong>
              <span>{t("firstrun.workMode.idleBody")}</span>
            </div>
            <Segmented<IdleChoice>
              label={t("firstrun.workMode.idleTitle")}
              value={idle}
              options={options}
              onChange={(v) => set({ idle: v })}
            />
          </div>
        </div>
      </section>
    </Stage>
  );
}

/* 6 · Models: present or missing only when the core says so (models_info); otherwise "not checked yet" */
function ModelRow({ state, away, title, body, missingBody, onRecheck }: { state: ModelState; away?: NotHere | null; title: string; body: string; missingBody: string; onRecheck: () => void }) {
  const { t } = useTranslation();
  // Writing done elsewhere, or live words off: there is no model to look for.
  if (away)
    return (
      <div className="fr-row">
        <Tick tone="idle" />
        <div className="fr-row-text">
          <strong>{title}</strong>
          <span>
            {away.off
              ? t("dictationSettings.models.liveOff")
              : `${t("dictationSettings.models.runsAt", { name: away.names })}. ${t("dictationSettings.models.nothingToDownload")}`}
          </span>
        </div>
      </div>
    );
  return (
    <div className="fr-row">
      {state === "checking" ? (
        <span className="fr-tick" data-tone="idle" aria-hidden="true">
          <Spinner label={t("firstrun.models.checking")} />
        </span>
      ) : (
        <Tick tone={state === "missing" ? "warn" : state === "unknown" ? "idle" : undefined} />
      )}
      <div className="fr-row-text">
        <strong>{title}</strong>
        <span>{state === "missing" ? missingBody : body}</span>
      </div>
      {state === "present" && <StatusDot hue="foam">{t("firstrun.models.onPc")}</StatusDot>}
      {state === "checking" && <StatusDot hue="neutral">{t("firstrun.models.checking")}</StatusDot>}
      {state === "unknown" && <StatusDot hue="neutral">{t("firstrun.models.unknown")}</StatusDot>}
      {(state === "missing" || state === "unknown") && (
        <Button size="sm" onClick={onRecheck}>
          {t("firstrun.models.checkAgain")}
        </Button>
      )}
    </div>
  );
}

export function ModelsStep({ next, back }: StepProps) {
  const { t } = useTranslation();
  const models = useModels();
  // Writing may run elsewhere, and live words may be off; the rest of speech always runs here.
  const [config, reload] = useAiConfig();
  const liveOff = notHere(config, "live_speech");
  const writingAway = notHere(config, "writing");
  const known = models.settled ?? models;
  // d165: a final pass its settings turn off needs no model, so it has no row and counts as there.
  const speechOf = (m: typeof known) => [...(liveOff ? [] : [m.speech]), m.meetingSpeech, ...(m.finalPass !== "off" ? [m.finalPass] : [])];
  const allOf = (m: typeof known) => [...speechOf(m), ...(writingAway ? [] : [m.writer])];
  const states = allOf(models);
  const allThere = states.every((s) => s === "present");
  // The page's shape follows the last answer, so a check never takes a running download off it.
  const allKnown = allOf(known).every((s) => s === "present");
  // A missing speech model is a fault; a missing writing model is a choice, offered once it is known
  // where writing runs.
  const speechMissing = speechOf(known).some((s) => s === "missing");
  const chooseWriting = config !== undefined && !writingAway && known.writer === "missing";
  // vc-hunt-M16: Check again goes while it checks, and for good once the model is found; say what
  // the check found.
  const [rechecked, setRechecked] = useState(false);
  const checking = states.some((s) => s === "checking");
  const recheck = () => {
    setRechecked(true);
    models.recheck();
  };
  const said = !rechecked
    ? undefined
    : checking
      ? t("firstrun.models.checkingAnnounce")
      : allThere
        ? t("firstrun.models.foundAnnounce")
        : t("firstrun.models.missingAnnounce");
  const places = usePlaces(...SPEECH);
  return (
    <Stage
      title={allKnown ? t("firstrun.models.title") : speechMissing ? t("firstrun.models.titleMissing") : chooseWriting ? t("firstrun.place.title") : t("firstrun.models.titleUnchecked")}
      lede={
        chooseWriting && !speechMissing
          ? t("firstrun.place.lede")
          : places
          ? t(allKnown ? "firstrun.models.ledeAway" : "firstrun.models.ledeUncheckedAway", { places })
          : t(allKnown ? "firstrun.models.lede" : "firstrun.models.ledeUnchecked")
      }
      announce={said}
      actions={<NavBar back={back} next={next} />}
    >
      <PlaceChoice config={config} offer={chooseWriting} speechMissing={speechMissing} reload={reload} onDownloaded={recheck} />
      <section aria-label={t("firstrun.models.label")}>
        <div className="fr-rows">
          <ModelRow
            state={models.speech}
            away={liveOff}
            title={t("firstrun.models.speechTitle")}
            body={t("firstrun.models.speechBody")}
            missingBody={t("firstrun.models.speechMissing")}
            onRecheck={recheck}
          />
          <ModelRow
            state={models.writer}
            away={writingAway}
            title={t("firstrun.models.writingTitle")}
            body={t("firstrun.models.writingBody")}
            missingBody={t("firstrun.models.writingMissing")}
            onRecheck={recheck}
          />
          {models.finalPass !== "off" && (
            <ModelRow
              state={models.finalPass}
              title={t("firstrun.models.finalPassTitle")}
              body={t("firstrun.models.finalPassBody")}
              missingBody={t("firstrun.models.finalPassMissing")}
              onRecheck={recheck}
            />
          )}
          <ModelRow
            state={models.meetingSpeech}
            title={t("firstrun.models.meetingSpeechTitle")}
            body={t("firstrun.models.meetingSpeechBody")}
            missingBody={t("firstrun.models.meetingSpeechMissing")}
            onRecheck={recheck}
          />
          <div className="fr-row">
            <div className="fr-row-text">
              <strong>{t("firstrun.models.folder")}</strong>
              {/* app/ai/src/models.rs: WHISPER_MODELS if set, else Whisper-models in the profile folder. */}
              <span>{t("firstrun.models.folderBody")}</span>
            </div>
          </div>
        </div>
      </section>
    </Stage>
  );
}

/* 7 · Agent (optional): paste a key, or set it as an environment variable */
const KEY_NAME = "WHISPER_ANTHROPIC_API_KEY";

export function AgentStep({ next, back }: StepProps) {
  const { t } = useTranslation();
  const { set } = useFirstRun();
  const key = useAgentKey();
  const [config, reload] = useAiConfig();
  const agent = config?.features.find((i) => i.feature === "agent");
  /** The agent is set to run somewhere other than Anthropic: nothing here is about its key or its cost. */
  const elsewhere = !!config && !!agent && agent.choice.source !== "off" && !atAnthropic(config.providers, agent.choice);
  /** A key is already there, so the step is not one to skip. */
  const keyed = !elsewhere && (key.env || agent?.has_key === true || agent?.key_from_env === true);
  const [copied, setCopied] = useState<"yes" | "no" | null>(null);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(KEY_NAME);
      setCopied("yes");
    } catch {
      setCopied("no");
    }
  };
  const status =
    key.state === "found"
      ? { hue: "foam" as const, text: t("firstrun.agent.found") }
      : key.state === "missing"
        ? { hue: "neutral" as const, text: t("firstrun.agent.missing") }
        : null;
  return (
    <Stage
      title={t("firstrun.agent.title")}
      lede={t("firstrun.agent.lede")}
      actions={
        <NavBar
          back={back}
          next={() => {
            set({ agentSkipped: false });
            next();
          }}
          extra={
            keyed ? undefined : (
              <Button
                size="lg"
                onClick={() => {
                  set({ agentSkipped: true });
                  next();
                }}
              >
                {t("firstrun.nav.skip")}
              </Button>
            )
          }
        />
      }
    >
      {config && agent && <AgentKeyField info={agent} providers={config.providers} fromEnv={key.env} reload={reload} />}
      {/* Beside the field: who is charged. */}
      {!elsewhere && <p className="fr-meta">{t("firstrun.agent.cost")}</p>}
      <details className="fr-other">
        <summary>{t("firstrun.agent.otherWays")}</summary>
        <section className="fr-card" aria-label={t("firstrun.agent.howLabel")}>
          <ol className="fr-howsteps">
            <li>
              <span>
                <Trans i18nKey="firstrun.agent.step1" components={{ b: <strong /> }} />
              </span>
            </li>
            <li>
              <span>
                <Trans i18nKey="firstrun.agent.step2" components={{ b: <strong /> }} />
                <span className="fr-copyline">
                  <span className="fr-mono">{KEY_NAME}</span>
                  <Button variant="ghost" size="sm" onClick={copy}>
                    {copied === "yes" ? t("firstrun.agent.copied") : t("firstrun.agent.copy")}
                  </Button>
                </span>
              </span>
            </li>
            <li>
              <span>{t("firstrun.agent.step3")}</span>
            </li>
            <li>
              <span>
                <Trans i18nKey="firstrun.agent.step4" components={{ b: <strong /> }} />
              </span>
            </li>
          </ol>
        </section>
        {copied === "no" && <p className="fr-meta">{t("firstrun.agent.copyFailed")}</p>}
        <div className="fr-card" style={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: 14, padding: "14px 20px" }}>
          {status && key.state !== "found" && <StatusDot hue={status.hue}>{status.text}</StatusDot>}
          <p className="fr-meta" style={{ flex: 1 }}>
            {status ? t("firstrun.agent.never") : t("firstrun.agent.checkedAtStart")}
          </p>
          {key.recheck && (
            <Button size="sm" onClick={key.recheck}>
              {t("firstrun.models.checkAgain")}
            </Button>
          )}
        </div>
      </details>
      {/* The agent's program isn't in the installer; the core starts the agent once it lands. */}
      <DownloadModels set="agent" onDone={() => {}} />
      <p className="fr-meta">{t("firstrun.agent.dashboard")}</p>
      {/* The same line as beside the agent's answers: one wording. */}
      <p className="fr-meta">{t("agent.aiNotice")}</p>
    </Stage>
  );
}

/* 8 · All set */
/** What stopped a take, in the overlay's own problem-and-fix words (overlay/errors.ts). */
function PracticeError({ message }: { message: string | null }) {
  const { t } = useTranslation();
  const { kind, detail } = describeError(message ?? "");
  return (
    <Callout tone="warn">
      {t(`overlay.errors.${kind}.title`)} {t(`overlay.errors.${kind}.fix`)}
      {kind === "unknown" && detail ? <span className="fr-take-detail">{detail}</span> : null}
    </Callout>
  );
}

/** The status line's key for a take, or null when there's nothing in progress to say. */
function practiceStatusKey(take: PracticeState): string | null {
  if (take.phase === "listening") {
    if (take.context === "open") return "context";
    return take.context === "added" ? "contextAdded" : "listening";
  }
  return take.phase === "writing" || take.phase === "draft" ? take.phase : null;
}

/**
 * The first real dictation (t9 onboarding-tryit): the steps of one take, lit as the core's overlay
 * events arrive. The core's own overlay appears over this box as over any text box, with the live
 * words and the draft, so the box draws no pill of its own and no level bars (t9-vf-52, 68).
 */
function FirstDictation({ keys }: { keys: string }) {
  const { t } = useTranslation();
  const take = usePractice();
  const steps = takeSteps(take);
  // Planner #39's lesson: press, speak, (optional) "hey whisper" and what it's for, Enter for the
  // draft, Enter or Accept to put it in; the keybind again cancels (the hint below the box).
  const labels = [
    t("firstrun.done.practice.steps.press", { keys }),
    t("firstrun.done.practice.steps.speak"),
    t("firstrun.done.practice.steps.context"),
    t("firstrun.done.practice.steps.draft"),
    t("firstrun.done.practice.steps.accept"),
  ];
  const statusKey = practiceStatusKey(take);
  const status = statusKey ? t(`firstrun.done.practice.status.${statusKey}`) : "";
  return (
    <div className="fr-take-box">
      <p className="fr-label">{t("firstrun.done.practice.label")}</p>
      <ol className="fr-take">
        {labels.map((label, i) => (
          <li key={i} data-state={steps[i]} aria-current={steps[i] === "now" ? "step" : undefined}>
            <span className="fr-take-mark" aria-hidden="true">
              {steps[i] === "done" ? <Check size={12} strokeWidth={2.5} /> : i + 1}
            </span>
            <span>{label}</span>
          </li>
        ))}
      </ol>
      <div className="fr-desk">
        <textarea
          id="fr-practice"
          className="w-textarea fr-practice"
          aria-label={t("firstrun.done.practice.boxLabel")}
          placeholder={t("firstrun.keybind.practicePlaceholder")}
        />
      </div>
      {/* One live region, there from the start, for the step under way and how the take ended
          (t9-vf-103); an error is its own alert. */}
      <div className="fr-take-live" role="status">
        <p className="fr-take-status">{status}</p>
        {take.phase === "done" && <Callout tone="ok">{t("firstrun.done.practice.result.done")}</Callout>}
        {take.phase === "copied" && <Callout tone="info">{t("firstrun.done.practice.result.copied")}</Callout>}
        {take.phase === "partly" && <Callout tone="info">{t("firstrun.done.practice.result.partly")}</Callout>}
        {take.phase === "cancelled" && <Callout tone="info">{t("firstrun.done.practice.result.cancelled", { keys })}</Callout>}
      </div>
      {take.phase === "failed" && <PracticeError message={take.error} />}
      <p className="fr-meta">{t("firstrun.done.practice.cancelHint", { keys })}</p>
    </div>
  );
}

/**
 * Work mode as it is now. work_mode_get counts Loading as on (vc-hunt-L7), so work_mode_state, which
 * says which, is asked first. Null: no answer.
 */
export async function readWorkMode(source?: Record<string, unknown>): Promise<WorkModeState | null> {
  const state = await callOptional("workModeState", [], source);
  if (state) return state.ok ? workModeStateOf({ state: state.data }) : null;
  const on = await callOptional("workModeGet", [], source);
  if (!on?.ok || typeof on.data !== "boolean") return null;
  return on.data ? "On" : "Off";
}

/**
 * All set's "Turn on work mode and try it" (planner #23). Missing command: unavailable; a refusal:
 * failed. work_mode_set returns at once and the models load on their own thread, so the answer comes
 * from the core's "work-mode" event: "loading" while it says Loading, "on" only at On, "failed" if it
 * falls back to Off (t9-vf-53, 65). With no change at all (it was already on, or already loading),
 * readWorkMode decides; an error there is a failure (t9-vf-66).
 */
export async function tryWorkMode(deps: {
  source?: Record<string, unknown>;
  subscribe?: (fn: (s: WorkModeState, error?: string | null) => void) => Promise<() => void>;
  onLoading?: () => void;
  /** The core's reason when a start ends in Off (the event's `error`). */
  onError?: (reason: string) => void;
  quietMs?: number;
  /** How long Loading may last with no On or Off after it before the try counts as failed (t9-vf-81). */
  loadMs?: number;
  sleep?: (ms: number) => Promise<void>;
} = {}): Promise<TryState> {
  const { source, subscribe = listenWorkMode, onLoading, onError, quietMs = 3000, loadMs = 300_000 } = deps;
  const sleep = deps.sleep ?? ((ms: number) => new Promise<void>((r) => setTimeout(r, ms)));
  let settle: (s: WorkModeState) => void = () => {};
  const settled = new Promise<WorkModeState>((r) => (settle = r));
  let sawLoading = false;
  // No command, nothing to listen for (t9-vf-84); a listen that rejects (no event channel) is a failed try.
  if (!optionalCommand("workModeSet", source)) return "unavailable";
  let unlisten: () => void;
  try {
    unlisten = await subscribe((s, error) => {
      if (s === "Loading") {
        sawLoading = true;
        onLoading?.();
      } else {
        if (s === "Off" && error) onError?.(error);
        settle(s);
      }
    });
  } catch {
    return "failed";
  }
  try {
    const res = await callOptional("workModeSet", [true], source);
    if (res === null) return "unavailable";
    if (!res.ok) return "failed";
    const first = await Promise.race([settled, sleep(quietMs).then(() => null)]);
    if (first) return first === "On" ? "on" : "failed";
    // Still loading: wait as long as the models take, but not for ever (t9-vf-81).
    if (sawLoading) return (await Promise.race([settled, sleep(loadMs).then(() => null)])) === "On" ? "on" : "failed";
    // No change at all: it was already on, or the core can't say.
    const now = await readWorkMode(source);
    if (now !== "Loading") return now === "On" ? "on" : "failed";
    onLoading?.();
    // Loading before this click (the tray), and no event since: not for ever either (t9-vf-81).
    return (await Promise.race([settled, sleep(loadMs).then(() => null)])) === "On" ? "on" : "failed";
  } finally {
    unlisten();
  }
}

type Tone = "ok" | "warn" | "idle";

/**
 * What All set says about each part, from what was actually checked (t9-vf-11, 11b): a tick only for
 * a confirmed state, a warning for a known problem, and a plain dash for anything not checked.
 */
export function summaryRows(s: {
  access: MicAccess;
  micCheck: MicCheck;
  speech: ModelState;
  writer: ModelState;
  /** The accuracy model: "off" when the final pass is off (d165). */
  finalPass: PassModelState;
  /** Meeting transcription's model (d165). */
  meetingSpeech: ModelState;
  agentSkipped: boolean;
  agentKey: AgentKey;
  tryState: TryState;
  /** Windows refused the dictation keybind (the core's KeybindUnavailable notice is active). */
  keybindRefused?: boolean;
  /** Writing runs on a server or online: no writing model is needed here. */
  writingAway?: boolean;
}): {
  mic: Tone;
  micKey: string;
  dictation: Tone;
  dictationKey: string;
  models: Tone;
  modelsKey: string;
  workOn: boolean;
  agent: Tone;
  agentKey: string;
} {
  const [mic, micKey]: [Tone, string] =
    s.access === "blocked"
      ? ["warn", "micBlocked"]
      : s.micCheck === "failed"
        ? ["warn", "micFailed"]
        : s.micCheck === "silent"
          ? ["warn", "micSilent"]
          : s.micCheck === "heard"
            ? ["ok", "micOk"]
            : s.access === "allowed"
              ? ["idle", "micAllowed"]
              : ["idle", "micUnchecked"];
  // d165: the accuracy model counts while the final pass is on (off needs no model), and meeting
  // transcription's model always; each has its own missing words, as the Models step's rows do.
  const others: [ModelState | PassModelState, string][] = [
    ...(s.writingAway ? [] : [[s.writer, "modelsWriterMissing"] as [ModelState, string]]),
    ...(s.finalPass === "off" ? [] : [[s.finalPass, "modelsFinalPassMissing"] as [PassModelState, string]]),
    [s.meetingSpeech, "modelsMeetingSpeechMissing"],
  ];
  const othersMissing = others.filter(([state]) => state === "missing");
  const missing = s.speech === "missing" || othersMissing.length > 0;
  const all = s.speech === "present" && others.every(([state]) => state === "present");
  const models: Tone = all ? "ok" : missing ? "warn" : "idle";
  // Dictation works without the others (drafts go in as said, the live words go in, meetings are apart),
  // so only a missing speech model blocks it, and the row says that first. Two or more others missing
  // can't each be named in one row: it says some are, and the Models step says which.
  const modelsKey = all
    ? s.writingAway
      ? "modelsWritingAwayBody"
      : "modelsAllBody"
    : s.speech === "missing"
      ? "modelsMissing"
      : othersMissing.length > 1
        ? "modelsSeveralMissing"
        : othersMissing.length === 1
          ? othersMissing[0][1]
          : "modelsUnknown";
  // Dictation needs a working microphone and the speech model; the keybind alone proves nothing, but a
  // keybind Windows refused stops it whatever else checks out (vc-hunt-M15).
  const [dictation, dictationKey]: [Tone, string] = s.keybindRefused
    ? ["warn", "dictationKeybindRefused"]
    : mic === "warn" || s.speech === "missing"
      ? ["warn", "dictationBlocked"]
      : mic === "ok" && s.speech === "present"
        ? ["ok", "dictationBody"]
        : ["idle", "dictationUnchecked"];
  const agent: Tone = s.agentSkipped ? "idle" : s.agentKey === "found" ? "ok" : "idle";
  const agentKey = s.agentSkipped ? "agentSkipped" : s.agentKey === "found" ? "agentFound" : "agentRead";
  // On only when the core confirmed work_mode_set; never assumed (t9-vf-30).
  return { mic, micKey, dictation, dictationKey, models, modelsKey, workOn: s.tryState === "on", agent, agentKey };
}

const toneOf = (tone: Tone) => (tone === "ok" ? undefined : tone);

export function DoneStep({ back, onFinish, saving, saveFailed }: StepProps & { onFinish: () => void; saving: boolean; saveFailed: boolean }) {
  const { t } = useTranslation();
  const { idle, atLogin, agentSkipped, set, tryState, tryError, setTry, micCheck } = useFirstRun();
  const { access } = useMicAccess();
  // d175: a portable copy never touches the login entry (vc-hunt-L8), so it isn't offered there.
  const [portable, setPortable] = useState(false);
  useEffect(() => {
    let alive = true;
    void callOptional("isPortable").then((r) => {
      if (alive && r?.ok && r.data === true) setPortable(true);
    });
    return () => {
      alive = false;
    };
  }, []);
  const models = useModels();
  const agent = useAgentKey();
  // Work mode stays off when setup ends (models never preload, planner #23); this turns it on on request.
  const turnOnAndTry = async () => {
    setTry("turning");
    let reason: string | null = null;
    const result = await tryWorkMode({ onLoading: () => setTry("loading"), onError: (r) => (reason = r) });
    setTry(result, reason);
  };
  // Work mode can also change from the tray or the idle timer, while All set is open or while it
  // isn't (Back, a closed window). So it reads the core's state when it opens (vc-hunt-L37), then
  // follows its events. An event, or a start clicked meanwhile, is newer than that read and wins.
  useEffect(() => {
    let off: (() => void) | undefined;
    let alive = true;
    let heard = false;
    void listenWorkMode((s, error) => {
      heard = true;
      const now = useFirstRun.getState().tryState;
      // "turning" is a start of its own before its first change: tryWorkMode settles that one.
      if (now === "turning") return;
      if (s === "Loading") setTry("loading");
      else if (s === "On") setTry("on");
      else if (now === "loading" && error) setTry("failed", error);
      else if (now === "loading" || now === "on") setTry("off");
    })
      .then((f) => (alive ? (off = f) : f()))
      .catch(() => {}); // no event channel (t9-vf-84): the state read below still shows
    const opened = useFirstRun.getState().tryState;
    void readWorkMode().then((s) => {
      const now = useFirstRun.getState().tryState;
      // No command, or an error: what it showed stays.
      if (!alive || heard || now !== opened || !s) return;
      if (s === "Loading") setTry("loading");
      else if (s === "On" && now !== "on") setTry("on");
      else if (s === "Off" && (now === "on" || now === "loading")) setTry("off");
    });
    return () => {
      alive = false;
      off?.();
    };
  }, [setTry]);
  const key = useKeybinds().dictation;
  // With no key known, its sentences say "your dictation key": never a guessed one.
  const keys = key ?? t("firstrun.yourKey");
  const startKeys = key ?? t("firstrun.yourKeyStart");
  // The saved microphone is an id (t6-23); All set names it.
  const mics = useMicrophones();
  const micName = micLabel(mics.selected, mics.devices ?? []) ?? t("firstrun.mic.default");
  const idleText = t(`firstrun.workMode.idle.${idle}`);
  // vc-hunt-M15: while Windows refuses the keybind, neither the lede nor the practice tells you to press it.
  const keybindRefused = useKeybindRefused();
  // Any feature: the models row must not read as if they all run here.
  const places = usePlaces();
  const [config] = useAiConfig();
  const writingAway = notHere(config, "writing");
  const rows = summaryRows({
    access,
    micCheck,
    speech: models.speech,
    writer: models.writer,
    finalPass: models.finalPass,
    meetingSpeech: models.meetingSpeech,
    agentSkipped,
    agentKey: agent.state,
    tryState,
    keybindRefused,
    writingAway: writingAway !== null,
  });
  const trying = tryState === "on";
  return (
    <Stage
      title={t("firstrun.done.title")}
      // vc-hunt-M16: turning work mode on takes its button away; the practice box comes next.
      announce={trying ? t("firstrun.done.tryOnAnnounce") : tryState === "unavailable" ? t("firstrun.done.tryUnavailable", { keys }) : undefined}
      focusTo={trying ? "fr-practice" : undefined}
      lede={
        keybindRefused ? (
          t("firstrun.done.ledeNoKeybind")
        ) : (
          <Trans i18nKey="firstrun.done.lede" values={{ keys }} components={{ k: key ? <Kbd keys={key} /> : <span /> }} />
        )
      }
      actions={<NavBar back={back} next={onFinish} nextLabel={saving ? t("firstrun.done.saving") : t("firstrun.done.start")} nextDisabled={saving} />}
    >
      {keybindRefused ? (
        <KeybindRefused />
      ) : (
        <>
          <section className="fr-card" aria-labelledby="fr-try">
            <div className="fr-rows">
              <div className="fr-row">
                <div className="fr-row-text">
                  <strong id="fr-try">{t("firstrun.done.tryTitle")}</strong>
                  <span>{t("firstrun.done.tryBody", { keys })}</span>
                </div>
                {!trying && tryState !== "unavailable" && (
                  <Button variant="secondary" onClick={turnOnAndTry} loading={tryState === "turning" || tryState === "loading"}>
                    {tryState === "turning"
                      ? t("firstrun.done.tryLoading")
                      : tryState === "loading"
                        ? t("firstrun.done.tryLoadingModels")
                        : t("firstrun.done.tryButton")}
                  </Button>
                )}
              </div>
            </div>
            {trying && <FirstDictation keys={keys} />}
          </section>
          {tryState === "failed" && (
            <Callout tone="warn">
              {tryError ? t("firstrun.done.tryFailedReason", { reason: tryError }) : t("firstrun.done.tryFailed")}
            </Callout>
          )}
          {tryState === "unavailable" && <Callout tone="warn">{t("firstrun.done.tryUnavailable", { keys })}</Callout>}
        </>
      )}

      {/* Start with Windows: on by default, its own block, saved only when they finish (planner #22).
          Not in a portable copy (d175). */}
      {!portable && (
        <section className="fr-card" aria-labelledby="fr-boot">
          <div className="fr-rows">
            <div className="fr-row">
              <div className="fr-row-text">
                <strong id="fr-boot">{t("firstrun.done.bootTitle")}</strong>
                <span>{t("firstrun.done.bootBody")}</span>
              </div>
              <Switch checked={atLogin} onChange={(v) => set({ atLogin: v })} labelledBy="fr-boot" />
            </div>
          </div>
        </section>
      )}

      <section className="fr-card" aria-label={t("firstrun.done.label")}>
        <div className="fr-rows">
          <div className="fr-row">
            <Tick tone={toneOf(rows.mic)} />
            <div className="fr-row-text">
              <strong>{t("firstrun.steps.microphone")}</strong>
              <span>{t(`firstrun.done.${rows.micKey}`, { name: micName })}</span>
            </div>
          </div>
          <div className="fr-row">
            <Tick tone={toneOf(rows.dictation)} />
            <div className="fr-row-text">
              <strong>{t("firstrun.done.dictation")}</strong>
              <span>{t(`firstrun.done.${rows.dictationKey}`, { keys: startKeys })}</span>
            </div>
          </div>
          <div className="fr-row">
            <Tick tone={rows.workOn ? undefined : "idle"} />
            <div className="fr-row-text">
              <strong>{t("firstrun.steps.workMode")}</strong>
              <span>
                {idle === "never"
                  ? t(rows.workOn ? "firstrun.done.workOnNever" : "firstrun.done.workOffNever")
                  : t(rows.workOn ? "firstrun.done.workOn" : "firstrun.done.workOff", { idle: idleText })}
              </span>
            </div>
          </div>
          <div className="fr-row">
            <Tick tone={toneOf(rows.models)} />
            <div className="fr-row-text">
              <strong>{t("firstrun.steps.models")}</strong>
              <span>
                {places && (rows.modelsKey === "modelsBody" || rows.modelsKey === "modelsAllBody")
                  ? t("firstrun.done.modelsAway", { places })
                  : t(`firstrun.done.${rows.modelsKey}`, { name: writingAway?.names })}
              </span>
            </div>
          </div>
          <div className="fr-row">
            <Tick tone={toneOf(rows.agent)} />
            <div className="fr-row-text">
              <strong>{t("firstrun.steps.agent")}</strong>
              <span>{t(`firstrun.done.${rows.agentKey}`)}</span>
            </div>
          </div>
        </div>
      </section>
      {saveFailed && <Callout tone="warn">{t("firstrun.done.saveFailed")}</Callout>}
    </Stage>
  );
}
