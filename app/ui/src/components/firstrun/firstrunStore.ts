import { create } from "zustand";

/** The first-run steps, in order. The rail shows every one; the order is the flow. */
export const STEPS = [
  "welcome",
  // The model choice comes first, so its download runs while the rest is set up.
  "models",
  "microphone",
  "keybind",
  "hey",
  "workMode",
  "agent",
  "done",
] as const;
export type FirstRunStep = (typeof STEPS)[number];

export const IDLE_CHOICES = ["15", "30", "60", "never"] as const;
export type IdleChoice = (typeof IDLE_CHOICES)[number];

/** What first run remembers between steps, and across a relaunch. */
export interface FirstRunProgress {
  step: FirstRunStep;
  /** Highest step reached: the rail ticks everything before it. */
  reached: FirstRunStep;
  idle: IdleChoice;
  /** Start Whisper with Windows: on by default, shown before finish, saved only on finish (planner #22). */
  atLogin: boolean;
  /** The agent step: skipped, or left with the key instructions read. */
  agentSkipped: boolean;
  /** What the microphone step's meter found, for All set (t9-vf-11b); kept across a relaunch (vc-hunt-L37). */
  micCheck: MicCheck;
}

export const STORAGE_KEY = "whisper.firstrun";
export const freshProgress = (): FirstRunProgress => ({
  step: "welcome",
  reached: "welcome",
  idle: "30",
  atLogin: true,
  agentSkipped: false,
  micCheck: "untested",
});

const isStep = (v: unknown): v is FirstRunStep =>
  typeof v === "string" && (STEPS as readonly string[]).includes(v);
const isIdle = (v: unknown): v is IdleChoice =>
  typeof v === "string" && (IDLE_CHOICES as readonly string[]).includes(v);
const isBool = (v: unknown): v is boolean => typeof v === "boolean";
const MIC_CHECKS = ["untested", "heard", "silent", "failed"] as const;
const isMicCheck = (v: unknown): v is MicCheck =>
  typeof v === "string" && (MIC_CHECKS as readonly string[]).includes(v);

/** Saved progress, field by field: anything malformed falls back to the fresh value. */
export function parseProgress(raw: unknown): FirstRunProgress {
  const base = freshProgress();
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return base;
  const f = raw as Record<string, unknown>;
  const own = (k: string) =>
    Object.prototype.hasOwnProperty.call(f, k) ? f[k] : undefined;
  const step = isStep(own("step")) ? (own("step") as FirstRunStep) : base.step;
  const savedReached = isStep(own("reached"))
    ? (own("reached") as FirstRunStep)
    : step;
  return {
    step,
    // Never behind the step being shown.
    reached: stepIndex(savedReached) < stepIndex(step) ? step : savedReached,
    idle: isIdle(own("idle")) ? (own("idle") as IdleChoice) : base.idle,
    atLogin: isBool(own("atLogin")) ? (own("atLogin") as boolean) : base.atLogin,
    agentSkipped: isBool(own("agentSkipped"))
      ? (own("agentSkipped") as boolean)
      : base.agentSkipped,
    micCheck: isMicCheck(own("micCheck")) ? (own("micCheck") as MicCheck) : base.micCheck,
  };
}

export const stepIndex = (s: FirstRunStep) => STEPS.indexOf(s);
export const nextStep = (s: FirstRunStep): FirstRunStep | null =>
  STEPS[stepIndex(s) + 1] ?? null;
export const prevStep = (s: FirstRunStep): FirstRunStep | null =>
  stepIndex(s) > 0 ? STEPS[stepIndex(s) - 1] : null;

const load = (): FirstRunProgress => {
  try {
    return parseProgress(JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "null"));
  } catch {
    return freshProgress();
  }
};

const persist = (p: FirstRunProgress) => {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(p));
  } catch {
    // Storage unavailable: a relaunch starts over, nothing worse.
  }
};

/**
 * All set's "Turn on work mode and try it": on only when work_mode_set confirmed it; "unavailable"
 * when the core has no such command (t9-vf-30). Kept in the store (not saved), so Back and forward
 * on All set doesn't forget that work mode is on (t9-vf-33). All set also reads work_mode_get when
 * it opens, since the tray or the idle timer may have changed it meanwhile (vc-hunt-L37).
 */
export type TryState = "off" | "turning" | "loading" | "on" | "unavailable" | "failed";

/** What the microphone step's meter found, for All set (t9-vf-11b). Saved with the progress (vc-hunt-L37). */
export type MicCheck = "untested" | "heard" | "silent" | "failed";

interface FirstRunState extends FirstRunProgress {
  tryState: TryState;
  /** Why the last start failed, as the core said it (work-mode event `error`); null otherwise. */
  tryError: string | null;
  setTry: (s: TryState, error?: string | null) => void;
  setMicCheck: (c: MicCheck) => void;
  set: (patch: Partial<Omit<FirstRunProgress, "reached">>) => void;
  go: (step: FirstRunStep) => void;
  /** Forget progress (finished, or starting over). */
  clear: () => void;
}

const pick = (s: FirstRunState): FirstRunProgress => ({
  step: s.step,
  reached: s.reached,
  idle: s.idle,
  atLogin: s.atLogin,
  agentSkipped: s.agentSkipped,
  micCheck: s.micCheck,
});

export const useFirstRun = create<FirstRunState>()((set, get) => ({
  ...load(),
  tryState: "off",
  tryError: null,
  setTry: (tryState, error = null) => set({ tryState, tryError: tryState === "failed" ? error : null }),
  // Once heard, a later quiet spell doesn't take it back.
  setMicCheck: (micCheck) => {
    set({ micCheck: get().micCheck === "heard" && micCheck === "silent" ? "heard" : micCheck });
    persist(pick(get()));
  },
  set: (patch) => {
    set(patch);
    persist(pick(get()));
  },
  go: (step) => {
    const reached =
      stepIndex(step) > stepIndex(get().reached) ? step : get().reached;
    set({ step, reached });
    persist(pick(get()));
  },
  clear: () => {
    try {
      localStorage.removeItem(STORAGE_KEY);
    } catch {
      // ignore
    }
    set({ ...freshProgress(), tryState: "off", tryError: null });
  },
}));
