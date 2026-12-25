/* eslint-disable i18next/no-literal-string -- test fixtures, never shown to users */
import { renderToStaticMarkup as html } from "react-dom/server";
import { beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

vi.mock("@/bindings", () => ({ commands: {}, events: {} }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));
vi.mock("@/components/settings/ai/DownloadLine", () => ({ DownloadLine: () => <span data-testid="download-line" /> }));
const settings: Record<string, unknown> = {};
// Server rendering reads a zustand store's initial snapshot; read the live state instead,
// so a test can put first run on any step. The store's own logic is the real one.
vi.mock("./firstrunStore", async (importOriginal) => {
  const real = await importOriginal<typeof import("./firstrunStore")>();
  const live = Object.assign(() => real.useFirstRun.getState(), real.useFirstRun);
  return { ...real, useFirstRun: live };
});
// What the core "answers", per test: Windows mic access and models_info. Defaults match a build
// without those commands (unknown), which is also what server rendering sees before effects run.
const core = vi.hoisted(() => ({
  access: "checking" as string,
  speech: "unknown" as string,
  writer: "unknown" as string,
  finalPass: "unknown" as string,
  meetingSpeech: "unknown" as string,
}));
// A static render runs no effects: the AI choices are read as "can't say".
vi.mock("@/components/settings/ai/place", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/components/settings/ai/place")>()),
  useAiConfig: () => [null, async () => {}],
}));
vi.mock("./useFirstRunBackend", async (importOriginal) => {
  const real = await importOriginal<typeof import("./useFirstRunBackend")>();
  return {
    ...real,
    useMicAccess: () => ({ access: core.access, openSettings: () => {} }),
    useModels: () => ({
      speech: core.speech,
      writer: core.writer,
      finalPass: core.finalPass,
      meetingSpeech: core.meetingSpeech,
      recheck: () => {},
    }),
  };
});
vi.mock("@/hooks/useSettings", () => ({
  useSettings: () => ({
    getSetting: (k: string) => settings[k],
    updateSetting: vi.fn(),
  }),
}));

import {
  STEPS,
  freshProgress,
  nextStep,
  parseProgress,
  prevStep,
  useFirstRun,
} from "./firstrunStore";
import { DoneStep, MicrophoneStep, summaryRows, tryWorkMode } from "./screens";
import { FirstRun } from "./FirstRun";
import BrandMark from "../icons/BrandMark";
import TextLogo from "../icons/TextLogo";
import { ErrorBoundary } from "../ErrorBoundary";

beforeAll(async () => {
  await i18n.use(initReactI18next).init({
    resources: { en: { translation: en } },
    lng: "en",
    interpolation: { escapeValue: false },
    react: { useSuspense: false },
  });
});

beforeEach(() => {
  for (const k of Object.keys(settings)) delete settings[k];
  useFirstRun.setState(freshProgress());
  Object.assign(core, { access: "checking", speech: "unknown", writer: "unknown", finalPass: "unknown", meetingSpeech: "unknown" });
});

const render = () => html(<FirstRun onComplete={() => {}} />);

describe("parseProgress", () => {
  it("anything that isn't an object starts fresh", () => {
    for (const raw of [null, undefined, 3, "welcome", [], true]) {
      expect(parseProgress(raw)).toEqual(freshProgress());
    }
  });
  it("keeps good fields and drops bad ones one by one", () => {
    const p = parseProgress({ step: "models", idle: "45", atLogin: false, agentSkipped: "yes" });
    expect(p.step).toBe("models");
    expect(p.idle).toBe("30");
    expect(p.atLogin).toBe(false);
    expect(p.agentSkipped).toBe(false);
  });
  it("reached is never behind the step shown", () => {
    expect(parseProgress({ step: "agent", reached: "welcome" }).reached).toBe("agent");
    expect(parseProgress({ step: "hey", reached: "done" }).reached).toBe("done");
  });
  it("reads only its own keys", () => {
    const raw = JSON.parse('{"__proto__": {"step": "done"}}');
    expect(parseProgress(raw).step).toBe("welcome");
  });
});

describe("step order", () => {
  it("runs welcome to done, eight steps", () => {
    expect(STEPS).toHaveLength(8);
    expect(STEPS[0]).toBe("welcome");
    expect(STEPS[7]).toBe("done");
  });
  it("next and back stop at the ends", () => {
    expect(prevStep("welcome")).toBeNull();
    expect(nextStep("done")).toBeNull();
    // The model choice comes right after Welcome: the download runs while the rest is set up.
    expect(nextStep("welcome")).toBe("models");
    expect(nextStep("models")).toBe("microphone");
    expect(prevStep("microphone")).toBe("models");
    expect(nextStep("workMode")).toBe("agent");
  });
  it("going back keeps how far they got", () => {
    useFirstRun.getState().go("keybind");
    useFirstRun.getState().go("microphone");
    expect(useFirstRun.getState().reached).toBe("keybind");
  });
});

describe("FirstRun", () => {
  it("opens on Welcome with every step on the rail and only Welcome current", () => {
    const out = render();
    expect(out).toContain("Welcome to Tellwright");
    for (const label of ["Microphone", "Your keybind", "Hey whisper", "Work mode", "Models", "Agent", "All set"]) {
      expect(out).toContain(label);
    }
    expect(out.match(/aria-current="step"/g)).toHaveLength(1);
    expect(out).toContain("Get started");
    // The download keeps its line in setup, whatever step is shown.
    expect(out).toContain('data-testid="download-line"');
    // Nothing ahead of the current step can be jumped to.
    expect(out).not.toContain('<button type="button"><span class="fr-knot"');
  });

  it("ticks the steps already done and lets them be revisited", () => {
    useFirstRun.getState().go("workMode");
    const out = render();
    expect(out.match(/data-state="done"/g)).toHaveLength(5);
    expect(out.match(/<button type="button"><span class="fr-knot"/g)).toHaveLength(5);
    expect(out).toContain("Turn off after");
  });

  // Server rendering runs no effect, so the core has not said the key yet: none is shown, and never
  // the old settings field's (the registered key: firstrun.dom.test.tsx).
  it("names no key before the core says it, never the old setting's", () => {
    settings.bindings = { transcribe: { current_binding: "ctrl+shift+d" } };
    useFirstRun.getState().go("keybind");
    const out = render();
    expect(out).toContain("Your dictation key");
    expect(out).not.toContain("Ctrl plus");
  });

  it("the agent step gives instructions and never asks for the key itself", () => {
    useFirstRun.getState().go("agent");
    const out = render();
    expect(out).toContain("WHISPER_ANTHROPIC_API_KEY");
    expect(out).toContain("Skip for now");
    expect(out).not.toMatch(/<input/);
    expect(out).not.toMatch(/<textarea/);
  });

  it("work mode has no 'turn on at finish' switch", () => {
    useFirstRun.getState().go("workMode");
    const out = render();
    expect(out).toContain("Turn off after");
    expect(out).not.toContain("when I finish setup");
    expect(out).not.toContain('role="switch"');
  });

  it("the keybind step shows dictation without starting it", () => {
    useFirstRun.getState().go("keybind");
    const out = render();
    expect(out).toContain("for real at the end of setup");
    expect(out).not.toContain("<textarea");
  });

  // t9-vf-10: nothing is shown as present unless models_info said so.
  it("models without a check say so, and never claim to be on this PC", () => {
    useFirstRun.getState().go("models");
    const out = render();
    expect(out).toContain("Writing model: Gemma 4 E2B");
    expect(out).toContain("Not checked yet");
    // A check that couldn't run can be tried again from here.
    expect(out).toContain("Check again");
    expect(out).not.toContain("On this PC");
    expect(out).not.toContain("already on this PC");
    expect(out).not.toMatch(/>Download|w-progress/);
  });

  it("models the core confirmed show as on this PC; a missing one says where it should be", () => {
    useFirstRun.getState().go("models");
    Object.assign(core, { speech: "present", writer: "present", finalPass: "present", meetingSpeech: "present" });
    expect(render()).toContain("Your models are already on this PC");
    Object.assign(core, { writer: "missing" });
    const out = render();
    expect(out).toContain("Choose where writing runs");
    expect(out).toContain("Not on this PC yet. Until a writing model is set up, drafts go in exactly as you said them.");
    expect(out).toContain("Whisper-models in your user folder, or the folder the WHISPER_MODELS variable names.");
    expect(out).toContain("Check again");
  });

  // d165: the accuracy model (the final pass's Parakeet) and meeting transcription's model each
  // have a row, which says so when the core finds the model missing.
  it("a missing accuracy or meeting transcription model says so in its own row (d165)", () => {
    useFirstRun.getState().go("models");
    Object.assign(core, { speech: "present", writer: "present", finalPass: "missing", meetingSpeech: "present" });
    let out = render();
    expect(out).toContain("Get the models");
    expect(out).toContain("Accuracy model");
    expect(out).toContain("dictation uses the live words");
    Object.assign(core, { finalPass: "present", meetingSpeech: "missing" });
    out = render();
    expect(out).toContain("Get the models");
    expect(out).toContain("Meeting transcription");
    expect(out).toContain("meetings get no transcript");
    // A final pass turned off in settings loads no model: no row, and nothing is missing.
    Object.assign(core, { finalPass: "off", meetingSpeech: "present" });
    out = render();
    expect(out).toContain("Your models are already on this PC");
    expect(out).not.toContain("Accuracy model");
  });

  // d165 copy: the step has a row per model (three or four), so its lede names no number of models
  // and doesn't say "both".
  it("the Models step's lede gives no count of models that goes stale", () => {
    useFirstRun.getState().go("models");
    Object.assign(core, { speech: "present", writer: "present", finalPass: "present", meetingSpeech: "present" });
    let out = render();
    expect(out).toContain("Your models are already on this PC");
    expect(out).not.toMatch(/\b(two|three|four) models\b/i);
    expect(out).not.toMatch(/\bboth\b/i);
    Object.assign(core, { speech: "unknown", writer: "unknown", finalPass: "unknown", meetingSpeech: "unknown" });
    out = render();
    expect(out).not.toMatch(/\b(two|three|four) models\b/i);
  });

  // t9-vf-14: the folder is the one app/ai/src/models.rs uses.
  it("names the models folder the core reads", () => {
    useFirstRun.getState().go("models");
    expect(render()).toContain("Whisper-models in your user folder, or the folder the WHISPER_MODELS variable names.");
  });

  it("All set marks a skipped agent and shows start with Windows, on (planner #22)", () => {
    useFirstRun.getState().go("done");
    useFirstRun.getState().set({ agentSkipped: true, idle: "60" });
    const out = render();
    expect(out).toContain("Skipped. You can set the key any time");
    expect(out).toMatch(/role="switch"[^>]*aria-checked="true"/);
    expect(out).toContain("Start Tellwright with Windows");
    // Work mode stays off at the end of setup (planner #23); trying it is a button.
    expect(out).toContain("Off until you turn it on; then turns off after 1 hour");
    expect(out).toContain("Turn on work mode and try it");
    expect(out).not.toContain("fr-practice");
    expect(out).toContain('role="switch"');
    expect(out).toContain("Start using Tellwright");
  });
});

describe("start with Windows (planner #22) and work mode (#23) defaults", () => {
  it("start with Windows is on by default (saved only on finish); work mode has no 'on at finish'", () => {
    expect(freshProgress().atLogin).toBe(true);
    expect(Object.keys(freshProgress())).not.toContain("workModeOnFinish");
  });
});

describe("the store forgets and resumes", () => {
  it("clear() starts over and removes what was saved", () => {
    const store = new Map<string, string>();
    vi.stubGlobal("localStorage", {
      setItem: (k: string, v: string) => store.set(k, v),
      getItem: (k: string) => store.get(k) ?? null,
      removeItem: (k: string) => store.delete(k),
    });
    useFirstRun.getState().go("models");
    expect(JSON.parse(store.get("whisper.firstrun")!)).toMatchObject({ step: "models" });
    // A relaunch resumes from what was saved.
    expect(parseProgress(JSON.parse(store.get("whisper.firstrun")!)).step).toBe("models");
    useFirstRun.getState().clear();
    expect(useFirstRun.getState().step).toBe("welcome");
    expect(store.has("whisper.firstrun")).toBe(false);
    vi.unstubAllGlobals();
  });
});

describe("Microphone step", () => {
  it("blocked by Windows: says so, opens the setting, waits, and lets them skip", () => {
    core.access = "blocked";
    const out = html(<MicrophoneStep next={() => {}} back={() => {}} />);
    expect(out).toContain("Windows is blocking the microphone");
    expect(out).toContain("Open microphone settings");
    expect(out).toContain("Let desktop apps access your microphone");
    expect(out).toContain("Skip for now");
    expect(out).toMatch(/<button[^>]*disabled=""[^>]*>Continue/);
    // t9-vf-17: the spinner beside its words is hidden, so they're read once.
    expect(out).toMatch(/<span aria-hidden="true"><span[^>]*w-spinner/);
  });
  it("allowed: the meter, and no box of heard words", () => {
    core.access = "allowed";
    const out = html(<MicrophoneStep next={() => {}} back={() => {}} />);
    expect(out).toContain("Windows lets Tellwright use the microphone");
    expect(out).toContain("Meter not available yet");
    expect(out).not.toContain("What Tellwright heard");
  });
});

// t9-vf-11: All set ticks only what was checked.
describe("summaryRows", () => {
  const base = { access: "allowed" as const, micCheck: "heard" as const, speech: "present" as const, writer: "present" as const, finalPass: "present" as const, meetingSpeech: "present" as const, agentSkipped: false, agentKey: "unknown" as const, tryState: "off" as const };
  it("everything confirmed is ticked", () => {
    expect(summaryRows(base)).toMatchObject({ mic: "ok", dictation: "ok", models: "ok", workOn: false, agent: "idle" });
  });
  // t9-vf-11b: the mic row follows the meter, and dictation is ticked only when mic and speech model are.
  it("the meter's result decides the mic row; allowed but untested is not a tick", () => {
    expect(summaryRows({ ...base, micCheck: "untested" })).toMatchObject({ mic: "idle", micKey: "micAllowed", dictation: "idle" });
    expect(summaryRows({ ...base, micCheck: "silent" })).toMatchObject({ mic: "warn", micKey: "micSilent", dictation: "warn" });
    expect(summaryRows({ ...base, micCheck: "failed" })).toMatchObject({ mic: "warn", micKey: "micFailed", dictation: "warn" });
  });
  it("dictation is never ticked on the keybind alone", () => {
    expect(summaryRows({ ...base, speech: "unknown" })).toMatchObject({ dictation: "idle", dictationKey: "dictationUnchecked" });
    expect(summaryRows({ ...base, speech: "missing" })).toMatchObject({ dictation: "warn", dictationKey: "dictationBlocked" });
  });
  it("a blocked mic or a missing model is a warning", () => {
    expect(summaryRows({ ...base, access: "blocked" })).toMatchObject({ mic: "warn", micKey: "micBlocked" });
    expect(summaryRows({ ...base, speech: "missing" })).toMatchObject({ models: "warn", modelsKey: "modelsMissing" });
  });
  // Without the writing model dictation still works (drafts go in as said), so
  // that row must not say "Dictation needs both" as the Models step says otherwise.
  it("a missing writing model alone says drafts go in as said", () => {
    expect(summaryRows({ ...base, writer: "missing" })).toMatchObject({ models: "warn", modelsKey: "modelsWriterMissing" });
    expect(summaryRows({ ...base, speech: "missing", writer: "missing" })).toMatchObject({ modelsKey: "modelsMissing" });
  });
  // d165: the accuracy model (when the final pass is on) and meeting transcription's model count in the
  // Models row like the speech and writing models; neither stops dictation.
  it("the accuracy and meeting transcription models count like the others (d165)", () => {
    expect(summaryRows(base)).toMatchObject({ models: "ok", modelsKey: "modelsAllBody" });
    const passMissing = { ...base, finalPass: "missing" as const };
    expect(summaryRows(passMissing)).toMatchObject({ models: "warn", modelsKey: "modelsFinalPassMissing", dictation: "ok" });
    const meetingMissing = { ...base, meetingSpeech: "missing" as const };
    expect(summaryRows(meetingMissing)).toMatchObject({ models: "warn", modelsKey: "modelsMeetingSpeechMissing", dictation: "ok" });
    // A final pass turned off loads no model, so it is neither missing nor unchecked.
    const passOff = { ...base, finalPass: "off" as const };
    expect(summaryRows(passOff)).toMatchObject({ models: "ok", modelsKey: "modelsAllBody" });
    const meetingUnchecked = { ...base, meetingSpeech: "unknown" as const };
    expect(summaryRows(meetingUnchecked)).toMatchObject({ models: "idle", modelsKey: "modelsUnknown" });
    // More than one missing beside the speech model: one row can't name each, so it says some are.
    const twoMissing = { ...base, writer: "missing" as const, meetingSpeech: "missing" as const };
    expect(summaryRows(twoMissing)).toMatchObject({ models: "warn", modelsKey: "modelsSeveralMissing" });
    // The speech model missing is still what the row says first: dictation needs it.
    const speechToo = { ...base, speech: "missing" as const, finalPass: "missing" as const };
    expect(summaryRows(speechToo)).toMatchObject({ models: "warn", modelsKey: "modelsMissing", dictation: "warn" });
  });
  it("anything not checked is neither ticked nor warned", () => {
    expect(summaryRows({ ...base, access: "unknown", micCheck: "untested", speech: "unknown", writer: "checking" })).toMatchObject({ mic: "idle", dictation: "idle", models: "idle", modelsKey: "modelsUnknown" });
  });
  it("work mode is on only when the core confirmed it", () => {
    expect(summaryRows({ ...base, tryState: "on" }).workOn).toBe(true);
    expect(summaryRows({ ...base, tryState: "unavailable" }).workOn).toBe(false);
    expect(summaryRows({ ...base, tryState: "failed" }).workOn).toBe(false);
  });
  it("the agent is ticked only when its key was found", () => {
    expect(summaryRows({ ...base, agentKey: "found" })).toMatchObject({ agent: "ok", agentKey: "agentFound" });
    expect(summaryRows({ ...base, agentSkipped: true, agentKey: "found" })).toMatchObject({ agent: "idle", agentKey: "agentSkipped" });
  });
});

describe("All set", () => {
  const done = (saveFailed = false) =>
    html(<DoneStep next={() => {}} back={() => {}} onFinish={() => {}} saving={false} saveFailed={saveFailed} />);
  it("shows a blocked mic and unchecked models as they are", () => {
    core.access = "blocked";
    const out = done();
    expect(out).toContain("Windows is blocking the microphone. Turn it on in Windows settings before you dictate.");
    expect(out).toContain("Not checked yet. Tellwright checks them when work mode turns on.");
    expect(out).toContain('data-tone="warn"');
  });
  it("a failed save says so and keeps the choices", () => {
    expect(done(true)).toContain("Tellwright couldn&#x27;t save your setup. Try again; your choices are kept.");
  });
});

// t9-vf-21: a crash in first run always leaves a way forward.
describe("ErrorBoundary", () => {
  it("Try again clears the failure so the step draws again", () => {
    const b = new ErrorBoundary({ context: "test", fallback: "panel", children: "ok" });
    b.state = ErrorBoundary.getDerivedStateFromError();
    b.setState = ((patch: object) => Object.assign(b.state, patch)) as typeof b.setState;
    b.retry();
    expect(b.state.failed).toBe(false);
    expect(b.render()).toBe("ok");
  });
  it("the panel carries the extra ways forward it is given", () => {
    const b = new ErrorBoundary({ context: "First run", fallback: "panel", children: "x", actions: <button type="button">Skip setup for now</button> });
    b.state = ErrorBoundary.getDerivedStateFromError();
    const out = html(<>{b.render()}</>);
    expect(out).toContain("Try again");
    expect(out).toContain("Skip setup for now");
  });
});

// The try button's real behaviour (missing, refused, confirmed) is tested by clicking it in
// firstrun.dom.test.tsx; this keeps the store's part.
describe("All set: the try state", () => {
  // t9-vf-33: the state lives in the store, so Back and forward keeps it; starting over clears it.
  it("survives leaving the step, and clear() resets it", () => {
    useFirstRun.getState().setTry("on");
    useFirstRun.getState().go("agent");
    useFirstRun.getState().go("done");
    expect(useFirstRun.getState().tryState).toBe("on");
    useFirstRun.getState().clear();
    expect(useFirstRun.getState().tryState).toBe("off");
  });
});

describe("Microphone step without the meter (t9-vf-33)", () => {
  it("doesn't promise moving bars", () => {
    core.access = "allowed";
    const out = html(<MicrophoneStep next={() => {}} back={() => {}} />);
    expect(out).toContain("You&#x27;ll hear it working at the end of setup.");
    expect(out).not.toContain("The bars move when Tellwright hears you");
  });
});

// t9-vf-53: work_mode_set returns before activation finishes; when the core can say, check it stayed on.
// t9-vf-53 / 65 / 66: "on" only when the core says On; loading is not on; errors are failures.
describe("tryWorkMode", () => {
  const ok = (data: unknown = null) => async () => ({ status: "ok", data });
  const noWait = async () => {};
  /** A fake core: work_mode_set answers, then the work-mode event plays the given states. */
  const core = (states: Array<"Off" | "Loading" | "On">, extra: Record<string, unknown> = {}) => {
    let emit: (s: "Off" | "Loading" | "On") => void = () => {};
    const subscribe = async (fn: typeof emit) => ((emit = fn), () => {});
    const source = {
      workModeSet: async () => {
        setTimeout(() => states.forEach((st) => emit(st)), 0);
        return { status: "ok", data: null };
      },
      ...extra,
    };
    return { source, subscribe };
  };
  it("missing command is unavailable; a refusal is failed", async () => {
    expect(await tryWorkMode({ source: {}, subscribe: async () => () => {}, sleep: noWait })).toBe("unavailable");
    expect(await tryWorkMode({ source: { workModeSet: async () => ({ status: "error", error: "x" }) }, subscribe: async () => () => {}, sleep: noWait })).toBe("failed");
  });
  it("Loading then On: reports loading first, then on", async () => {
    const seen: string[] = [];
    const c = core(["Loading", "On"]);
    const res = await tryWorkMode({ ...c, onLoading: () => seen.push("loading"), quietMs: 1000 });
    expect(seen).toEqual(["loading"]);
    expect(res).toBe("on");
  });
  it("Loading then Off (activation failed) is failed, never on", async () => {
    expect(await tryWorkMode({ ...core(["Loading", "Off"]), quietMs: 1000 })).toBe("failed");
  });
  it("still loading after the quiet period: waits for On rather than claiming it", async () => {
    let emit: (s: "Off" | "Loading" | "On") => void = () => {};
    const subscribe = async (fn: typeof emit) => ((emit = fn), () => {});
    const source = { workModeSet: async () => (setTimeout(() => emit("Loading"), 0), { status: "ok", data: null }), workModeGet: ok(true) };
    let done = false;
    const p = tryWorkMode({ source, subscribe, quietMs: 5 }).then((r) => ((done = true), r));
    await new Promise((r) => setTimeout(r, 30));
    expect(done).toBe(false);
    emit("On");
    expect(await p).toBe("on");
  });
  // t9-vf-81: Loading with no On or Off after it is not waited for forever.
  it("loading that never ends is failed after the load wait, not left turning", async () => {
    let emit: (s: "Off" | "Loading" | "On") => void = () => {};
    const subscribe = async (fn: typeof emit) => ((emit = fn), () => {});
    const source = { workModeSet: async () => (setTimeout(() => emit("Loading"), 0), { status: "ok", data: null }), workModeGet: ok(true) };
    const hung = new Promise<string>((r) => setTimeout(() => r("hung"), 500));
    expect(await Promise.race([tryWorkMode({ source, subscribe, quietMs: 5, loadMs: 30 }), hung])).toBe("failed");
  });
  it("already loading before the click, with no event after, is failed after the load wait (t9-vf-81)", async () => {
    const source = { workModeSet: ok(), workModeState: ok("Loading") };
    const hung = new Promise<string>((r) => setTimeout(() => r("hung"), 500));
    expect(await Promise.race([tryWorkMode({ source, subscribe: async () => () => {}, quietMs: 5, loadMs: 30 }), hung])).toBe("failed");
  });
  // t9-vf-84: a listen that rejects (no Tauri) is a failed try, not an exception; no listen for a missing command.
  it("a listen that rejects is failed, and a missing command never listens", async () => {
    const reject = async () => {
      throw new Error("no tauri");
    };
    expect(await tryWorkMode({ source: { workModeSet: ok() }, subscribe: reject, sleep: noWait })).toBe("failed");
    let listened = false;
    const spy = async () => ((listened = true), () => {});
    expect(await tryWorkMode({ source: {}, subscribe: spy, sleep: noWait })).toBe("unavailable");
    expect(listened).toBe(false);
  });
  it("no change at all: work_mode_get decides; its error is a failure (t9-vf-66)", async () => {
    expect(await tryWorkMode({ ...core([], { workModeGet: ok(true) }), sleep: noWait })).toBe("on");
    expect(await tryWorkMode({ ...core([], { workModeGet: ok(false) }), sleep: noWait })).toBe("failed");
    expect(await tryWorkMode({ ...core([], { workModeGet: async () => ({ status: "error", error: "x" }) }), sleep: noWait })).toBe("failed");
    expect(await tryWorkMode({ ...core([]), sleep: noWait })).toBe("failed");
  });
});

// vc-hunt-L37: what the microphone step's meter found is kept with the saved progress, so All set
// still says it after the window is closed and opened again.
describe("vc-hunt-L37: the mic check is kept with the saved progress", () => {
  it("setMicCheck saves it, a relaunch reads it back, and clear() forgets it", () => {
    const store = new Map<string, string>();
    vi.stubGlobal("localStorage", {
      setItem: (k: string, v: string) => store.set(k, v),
      getItem: (k: string) => store.get(k) ?? null,
      removeItem: (k: string) => store.delete(k),
    });
    useFirstRun.getState().go("done");
    useFirstRun.getState().setMicCheck("heard");
    expect(JSON.parse(store.get("whisper.firstrun")!)).toMatchObject({ step: "done", micCheck: "heard" });
    expect(parseProgress(JSON.parse(store.get("whisper.firstrun")!)).micCheck).toBe("heard");
    useFirstRun.getState().clear();
    expect(useFirstRun.getState().micCheck).toBe("untested");
    vi.unstubAllGlobals();
  });

  it("parseProgress keeps a good mic check and drops a bad one; a fresh start is untested", () => {
    expect(freshProgress().micCheck).toBe("untested");
    for (const c of ["untested", "heard", "silent", "failed"] as const) expect(parseProgress({ micCheck: c }).micCheck).toBe(c);
    expect(parseProgress({ micCheck: "loud" }).micCheck).toBe("untested");
    expect(parseProgress({ micCheck: 1 }).micCheck).toBe("untested");
  });
});

// t9-vf-95, vf-101: first run's rail and the app's wordmark draw the one brand mark and nothing else
// beside the name, so neither can grow a look-alike of its own.
describe("the brand is the one BrandMark", () => {
  const mark = html(<BrandMark />);

  it("on first run's rail", () => {
    expect(/<div class="fr-brand">(.*?)<\/div>/.exec(render())?.[1]).toBe(`${mark}${en.firstrun.rail.brand}`);
  });

  it("in the app's wordmark", () => {
    expect(html(<TextLogo />).replace(/^<span[^>]*>|<\/span>$/g, "")).toBe(`${mark}Tellwright`);
  });
});
