/**
 * Everything first run asks the core, in one place. Where the core has no command yet the hook
 * reports "unknown" and the screen says it hasn't been checked; it never shows a guess as fact.
 * The decisions are pure functions (optionalCommands.ts, micAccessFrom, foldLevels) so they're
 * tested without a DOM.
 */
import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { commands, events, type AudioDevice, type Notice } from "@/bindings";
import { findMic, realMics } from "@/lib/microphone";
import {
  callOptional,
  checkAgentKey,
  checkModels,
  optionalCommand,
  type PassPresence,
  type Presence,
} from "./optionalCommands";
import { useAiConfig } from "@/components/settings/ai/place";

/** "unknown" when the core can't say: the screen never blocks on it. */
export type MicAccess = "checking" | "allowed" | "blocked" | "unknown";

const POLL_MS = 2000;

/** Windows' answer, as first run reads it. Denied anywhere is blocked; only an explicit allow is allowed. */
export function micAccessFrom(s: {
  supported: boolean;
  overall_access: string;
  desktop_app_access: string;
}): MicAccess {
  if (!s.supported) return "unknown";
  if (s.overall_access === "denied" || s.desktop_app_access === "denied") return "blocked";
  if (s.overall_access === "allowed") return "allowed";
  return "unknown";
}

/** Windows microphone privacy: checked once, then every 2 s while blocked, so the page updates by itself. */
export function useMicAccess(): { access: MicAccess; openSettings: () => void } {
  const [access, setAccess] = useState<MicAccess>("checking");
  useEffect(() => {
    let alive = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const check = async () => {
      let next: MicAccess = "unknown";
      try {
        next = micAccessFrom(await commands.getWindowsMicrophonePermissionStatus());
      } catch {
        next = "unknown";
      }
      if (!alive) return;
      setAccess(next);
      if (next === "blocked") timer = setTimeout(check, POLL_MS);
    };
    check();
    return () => {
      alive = false;
      if (timer) clearTimeout(timer);
    };
  }, []);
  const openSettings = useCallback(() => {
    commands.openMicrophonePrivacySettings().catch(console.error);
  }, []);
  return { access, openSettings };
}

/** How often an empty microphone list is read again, so a mic plugged in shows up. */
const MIC_REREAD_MS = 2000;

/**
 * The microphones Windows lists, and the one Whisper uses: its id (AudioDevice.index), which dictation
 * opens by, or "" for the Windows default (t6-23). A name saved before t6-23 resolves to its device's id.
 */
export function useMicrophones({ watchWhileEmpty = false }: { watchWhileEmpty?: boolean } = {}) {
  const [devices, setDevices] = useState<AudioDevice[] | null>(null);
  const [selected, setSelected] = useState("");
  const [error, setError] = useState(false);
  // The saved choice as the core gave it, so a list that arrives later can still resolve it.
  const saved = useRef<string | null>(null);
  useEffect(() => {
    let alive = true;
    (async () => {
      const [list, current] = await Promise.all([
        commands.getAvailableMicrophones().catch(() => null),
        commands.getSelectedMicrophone().catch(() => null),
      ]);
      if (!alive) return;
      // The core's own "Default" entry isn't a microphone (vc-hunt-M14); the list draws its own default choice.
      const found = list?.status === "ok" ? realMics(list.data) : [];
      if (list?.status === "ok") setDevices(found);
      else {
        setDevices([]);
        setError(true);
      }
      if (current?.status === "ok") {
        saved.current = current.data === "default" ? "" : current.data;
        setSelected(findMic(saved.current, found)?.index ?? saved.current);
      }
    })();
    return () => {
      alive = false;
    };
  }, []);
  // "Plug one in and it appears here": while none is listed, or the list
  // failed, read it again every couple of seconds. Stops once one is found or the step closes.
  const empty = devices?.length === 0;
  useEffect(() => {
    if (!watchWhileEmpty || !empty) return;
    let alive = true;
    let reading = false;
    const id = setInterval(async () => {
      if (reading) return;
      reading = true;
      const list = await commands.getAvailableMicrophones().catch(() => null);
      reading = false;
      const found = list?.status === "ok" ? realMics(list.data) : [];
      if (!alive || found.length === 0) return;
      setError(false);
      setDevices(found);
      // Resolve the saved choice against the new list, unless it was changed meanwhile.
      const was = saved.current;
      if (was) setSelected((cur) => (cur === was ? (findMic(was, found)?.index ?? cur) : cur));
    }, MIC_REREAD_MS);
    return () => {
      alive = false;
      clearInterval(id);
    };
  }, [watchWhileEmpty, empty]);
  const choose = useCallback(async (id: string) => {
    const before = selected;
    setSelected(id);
    const res = await commands.setSelectedMicrophone(id || "default").catch(() => null);
    if (res?.status !== "ok") setSelected(before);
  }, [selected]);
  return { devices, selected, choose, error };
}

const BARS = 16;
const quiet = () => Array.from({ length: BARS }, () => 0.08);

/** Level above which the meter says "Hearing you"; below SILENCE for SILENT_MS it says only silence. */
const HEARING = 0.12;
/** "Hearing you" holds this long after the last loud level, so a pause between words doesn't flip it
 * (and re-announce it) every quarter second (t9-vf-17b). */
const HEARING_HOLD_MS = 1500;
const SILENCE = 0.02;
const SILENT_MS = 6000;

/**
 * Folds one level event into the meter's bars. The core may send one level (about 20 a second)
 * or a set of bars; either way the newest is on the right. Anything else is ignored.
 */
export function foldLevels(bars: number[], payload: unknown): number[] {
  const clean = (l: unknown) => (typeof l === "number" && Number.isFinite(l) ? Math.max(0, Math.min(1, l)) : 0);
  if (typeof payload === "number") return [...bars.slice(1), clean(payload)];
  if (Array.isArray(payload) && payload.length) {
    const next = payload.slice(-BARS).map(clean);
    while (next.length < BARS) next.unshift(0.08);
    return next;
  }
  if (payload && typeof payload === "object" && "level" in payload)
    return [...bars.slice(1), clean((payload as { level: unknown }).level)];
  return bars;
}

/** Work mode's state as the core reports it: the raw "work-mode" event (every window). */
export const WORK_MODE_EVENT = "work-mode";
export type WorkModeState = "Off" | "Loading" | "On";

/** `{ state: "Off" | "Loading" | "On", cause }` → the state; anything else → null. */
export function workModeStateOf(payload: unknown): WorkModeState | null {
  if (!payload || typeof payload !== "object") return null;
  const s = (payload as { state?: unknown }).state;
  return s === "Off" || s === "Loading" || s === "On" ? s : null;
}

/** The reason a start failed: runtime-2 sets `error` only on the Off that follows a failed Loading. */
export function workModeErrorOf(payload: unknown): string | null {
  if (!payload || typeof payload !== "object") return null;
  const e = (payload as { error?: unknown }).error;
  return typeof e === "string" && e.trim() ? e.trim() : null;
}

/** Listens to the core's work-mode changes (with the failure reason, if any); resolves to the unlisten. */
export function listenWorkMode(fn: (s: WorkModeState, error: string | null) => void): Promise<() => void> {
  return listen<unknown>(WORK_MODE_EVENT, ({ payload }) => {
    const s = workModeStateOf(payload);
    if (s) fn(s, workModeErrorOf(payload));
  });
}

/** The dictation overlay's event (D1-FLOW): first run follows a take through it. */
export const OVERLAY_EVENT = "overlay";

/** An overlay event as first run reads it: any object with a string `type`, its fields as sent. */
export type OverlayEventLite = { type: string; via?: string; message?: string; [k: string]: unknown };

/** Listens for the overlay event; a payload that isn't an object with a string `type` is dropped. */
export function listenOverlay(fn: (e: OverlayEventLite) => void): Promise<() => void> {
  return listen<unknown>(OVERLAY_EVENT, ({ payload }) => {
    if (payload && typeof payload === "object" && typeof (payload as { type?: unknown }).type === "string")
      fn(payload as OverlayEventLite);
  });
}

/** The first-run meter's event (Dictation Backend, ruling on t9-vf-32). */
export const MIC_METER_EVENT = "mic-meter";

/**
 * The core has one meter and an untargeted mic_level_stop, so starts and stops are serialised:
 * each start waits until the previous meter's stop has gone through, and each stop waits for its
 * own start. A stop can then only ever end its own start (t9-vf-31, t9-vf-50), however fast the
 * effect restarts (a saved mic replacing the default, a new pick, StrictMode's double run).
 */
let meterQueue: Promise<unknown> = Promise.resolve();

/** Test hook: forget any queued meter (each test starts from a clean core). */
export function resetMeterQueue() {
  meterQueue = Promise.resolve();
}

/** A start the core never answers counts as failed after this long, so the queue can't stick (t9-vf-64). */
export const METER_START_TIMEOUT_MS = 5000;

/** Counts meters, so a start that answers late knows whether a newer meter has begun since (t9-vf-80). */
let meterGeneration = 0;

export function startMeter(
  device: string | null,
  call: (name: string, args?: unknown[]) => Promise<unknown> = callOptional,
  timeoutMs = METER_START_TIMEOUT_MS,
): { started: Promise<unknown>; stop: () => Promise<unknown> } {
  const mine = ++meterGeneration;
  const started = meterQueue.then(() => {
    const real = call("micLevelStart", [device]);
    let timer: ReturnType<typeof setTimeout> | undefined;
    let late = false;
    const timeout = new Promise((r) =>
      (timer = setTimeout(() => {
        late = true;
        r({ ok: false });
      }, timeoutMs)),
    );
    return Promise.race([real, timeout]).finally(() => {
      clearTimeout(timer);
      // The stop for a timed-out start has gone out already; if it opens the mic after that, close it
      // again, unless a newer meter has begun (that one's own stop closes the mic).
      if (late) void real.then(() => (meterGeneration === mine ? call("micLevelStop") : undefined), () => {}).catch(() => {});
    });
  });
  let release: () => void = () => {};
  meterQueue = new Promise<void>((r) => (release = r));
  let stopped: Promise<unknown> | null = null;
  const stop = () =>
    (stopped ??= started
      .then(
        () => call("micLevelStop"),
        () => call("micLevelStop"),
      )
      .finally(release));
  return { started, stop };
}

export type MeterState = "starting" | "live" | "unavailable" | "failed";
export interface MicMeter {
  state: MeterState;
  levels: number[];
  hearing: boolean;
  /** Live, but nothing above a whisper for 6 s: likely muted. */
  silent: boolean;
}

/**
 * The microphone step's meter: mic_level_start / mic_level_stop from the core (planner #25), which
 * emit "mic-meter" (one RMS level, 0 to 1, about 20 a second) to the window that asked, with no model
 * and no work mode. "mic-level" is the overlay's own event and is never used here. Feature-detected: until
 * the core has the command the step says the test comes at the end of setup.
 */
export function useMicMeter(device: string, enabled: boolean): MicMeter {
  const has = !!optionalCommand("micLevelStart");
  const [state, setState] = useState<MeterState>(has ? "starting" : "unavailable");
  const [levels, setLevels] = useState<number[]>(quiet);
  const [silent, setSilent] = useState(false);
  const [hearing, setHearing] = useState(false);
  const lastSound = useRef(Date.now());
  const lastLoud = useRef(0);

  useEffect(() => {
    if (!has) return setState("unavailable");
    if (!enabled) return;
    let alive = true;
    setState("starting");
    setSilent(false);
    setHearing(false);
    lastSound.current = Date.now();
    lastLoud.current = 0;
    const off = listen<unknown>(MIC_METER_EVENT, ({ payload }) => {
      if (!alive) return;
      // Read the newest level here, not inside the state updater (React runs that later), so
      // "Hearing you" turns on with the event that earned it.
      const level = foldLevels(quiet(), payload)[BARS - 1];
      if (level > SILENCE) lastSound.current = Date.now();
      if (level > HEARING) lastLoud.current = Date.now();
      setLevels((bars) => foldLevels(bars, payload));
      setHearing(Date.now() - lastLoud.current < HEARING_HOLD_MS);
    });
    const tick = setInterval(() => {
      setSilent(Date.now() - lastSound.current > SILENT_MS);
      setHearing(Date.now() - lastLoud.current < HEARING_HOLD_MS);
    }, 250);
    const meter = startMeter(device || null);
    void meter.started.then((r) => {
      if (alive) setState((r as { ok?: boolean } | null)?.ok ? "live" : "failed");
    });
    return () => {
      alive = false;
      clearInterval(tick);
      off.then((f) => f()).catch(() => {});
      // Serialised with the next start (startMeter), so this stop can only end this start.
      void meter.stop();
      setLevels(quiet());
      setHearing(false);
    };
  }, [has, enabled, device]);

  const live = state === "live";
  return { state, levels, hearing: live && hearing, silent: live && silent && !hearing };
}

export type ModelState = "checking" | Presence;
/** The final pass's model: also "off" when its settings turn the pass off (d165). */
export type PassModelState = "checking" | PassPresence;

type ModelStates = { speech: ModelState; writer: ModelState; finalPass: PassModelState; meetingSpeech: ModelState };

const everyModel = (s: "checking" | "unknown"): ModelStates => ({ speech: s, writer: s, finalPass: s, meetingSpeech: s });

/**
 * Every model, through models_info(): present or missing only when the core says so, unknown
 * otherwise (no command yet, a failed call, or an answer without the flags). Never assumed.
 */
export function useModels(): ModelStates & { settled: ModelStates; recheck: () => void } {
  const [state, setState] = useState<ModelStates>(() => everyModel(optionalCommand("modelsInfo") ? "checking" : "unknown"));
  /** The last answer, which stands while the next check runs: what hangs on it is not taken down. */
  const [settled, setSettled] = useState<ModelStates>();
  const check = useCallback(async () => {
    if (optionalCommand("modelsInfo")) setState(everyModel("checking"));
    const next = await checkModels();
    setState(next);
    setSettled(next);
  }, []);
  useEffect(() => {
    void check();
  }, [check]);
  return { ...state, settled: settled ?? state, recheck: check };
}

/** Agent key: saved under AI models, or set in the environment (agent_key_present); never the key itself. */
export type AgentKey = "found" | "missing" | "unknown";
export function useAgentKey(): { state: AgentKey; env: boolean; recheck?: () => void } {
  const has = !!optionalCommand("agentKeyPresent");
  const [state, setState] = useState<AgentKey>("unknown");
  const [config] = useAiConfig();
  const saved = config?.features.find((i) => i.feature === "agent")?.has_key === true;
  const check = useCallback(async () => setState(await checkAgentKey()), []);
  useEffect(() => {
    if (has) void check();
  }, [has, check]);
  if (!has) return { state: saved ? "found" : "unknown", env: false };
  return { state: saved ? "found" : state, env: state === "found", recheck: check };
}

/** The notice the core keeps active while Windows refuses the dictation keybind (dictation/keybind.rs). */
const isKeybindRefused = (notices: readonly Notice[]) => notices.some((n) => n.code === "KeybindUnavailable");

/**
 * Whether Windows refused the dictation keybind (vc-hunt-M15). The core registers it at launch and,
 * while the combo has no keybind, keeps its KeybindUnavailable notice active; it clears the notice once
 * there is one. Listens first, then reads the active notices, so an event outranks a snapshot read
 * before it (as noticeStore does). False when the core can't say: a screen warns only about a refusal
 * the core reported.
 */
export function useKeybindRefused(): boolean {
  const [refused, setRefused] = useState(false);
  useEffect(() => {
    let alive = true;
    let changed = false;
    const off = (async () => {
      try {
        return await events.noticesChanged.listen(({ payload }) => {
          changed = true;
          if (alive) setRefused(isKeybindRefused(payload.notices));
        });
      } catch {
        return () => {};
      }
    })();
    void off
      .then(() => commands.getActiveNotices())
      .then((notices) => {
        if (alive && !changed) setRefused(isKeybindRefused(notices));
      })
      .catch(() => {});
    return () => {
      alive = false;
      void off.then((f) => f());
    };
  }, []);
  return refused;
}
