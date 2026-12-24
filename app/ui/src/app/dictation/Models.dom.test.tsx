// @vitest-environment happy-dom
// t6 Task 16 SM-UI (plan t6 Task 16; shape from Meetings FE): Settings ›
// Models shows the two text models by role. The dictation model loads in work mode; the meeting
// notes model loads only while meeting notes are made. Each row says its download and load state.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

type Handler = (e: { payload: unknown }) => void;
const h = vi.hoisted(() => {
  const listeners = new Map<string, Handler[]>();
  const fire = (name: string, payload: unknown) =>
    (listeners.get(name) ?? []).forEach((f) => f({ payload }));
  return {
    info: null as unknown,
    reads: 0,
    workModeSet: [] as unknown[],
    workMode: true,
    listeners,
    fire,
    /** What the core does after work_mode_set answers: by default, what the real one emits (its
     *  switch runs on its own thread, so the events come after the reply). */
    onSet: null as null | ((on: boolean) => void),
    /** work_mode_set's own failure (the call itself, not the start). */
    setFails: null as string | null,
    /** work_mode_get's answer, when a test holds it back (null: h.workMode at once). */
    getWorkMode: null as null | (() => Promise<boolean>),
  };
});

/** The core's `work-mode` event, as lib.rs emits it. */
const emitWorkMode = (state: "Off" | "Loading" | "On", error: string | null = null, cause = "Manual") =>
  h.fire("work-mode", { state, cause, error });

vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, fn: Handler) => {
    h.listeners.set(name, [...(h.listeners.get(name) ?? []), fn]);
    return () => h.listeners.set(name, (h.listeners.get(name) ?? []).filter((f) => f !== fn));
  },
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: async (cmd: string, args?: unknown) => {
    if (cmd === "models_info") {
      h.reads++;
      return typeof h.info === "function"
        ? (h.info as () => unknown)()
        : h.info;
    }
    if (cmd === "work_mode_set") {
      h.workModeSet.push(args);
      if (h.setFails) throw h.setFails;
      const on = (args as { on: boolean }).on;
      void Promise.resolve().then(() => {
        if (h.onSet) return h.onSet(on);
        h.workMode = on;
        const emit = (state: string) => h.fire("work-mode", { state, cause: "Manual", error: null });
        if (on) {
          emit("Loading");
          emit("On");
        } else emit("Off");
      });
      return null;
    }
    if (cmd === "work_mode_get") return h.getWorkMode ? h.getWorkMode() : h.workMode;
    if (cmd === "work_mode_idle_get") return "30";
    throw `command ${cmd} not found`;
  },
}));
vi.mock("@/bindings", () => ({
  commands: {
    getAppSettings: async () => ({
      status: "ok",
      data: { autostart_enabled: false },
    }),
  },
}));
vi.mock("./NotesFolder", () => ({ NotesFolder: () => null }));

import { Models } from "./Models";

const M = en.dictationSettings.models;
type State =
  | { state: "Unloaded" | "Loading" | "Ready" }
  | { state: "Failed"; reason: string };
const role = (status: State, over: Record<string, unknown> = {}) => ({
  model: "gemma-4-e4b-it-Q4_K_M.gguf",
  present: true,
  ctx_size: 8192,
  need_bytes: 6 * 1024 ** 3,
  shared: false,
  status,
  ...over,
});
const base = {
  speech_present: true,
  writer_present: true,
  speech_loaded: true,
  writer_loaded: true,
  ctx_size: 8192,
  need_bytes: 6 * 1024 ** 3,
  used_bytes: null,
  budget_bytes: null,
};

let host: HTMLDivElement;
let root: Root | null = null;
beforeAll(async () => {
  (
    globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
  ).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({
    resources: { en: { translation: en } },
    lng: "en",
    interpolation: { escapeValue: false },
    react: { useSuspense: false },
  });
});
beforeEach(() => {
  h.info = null;
  h.reads = 0;
  h.workModeSet = [];
  h.workMode = true;
  h.listeners.clear();
  h.onSet = null;
  h.setFails = null;
  h.getWorkMode = null;
  host = document.createElement("div");
  document.body.appendChild(host);
});
afterEach(() => {
  vi.useRealTimers();
  act(() => root?.unmount());
  root = null;
  host.remove();
});

const render = async () => {
  root = createRoot(host);
  await act(async () => root!.render(<Models />));
};
const card = (title: string) =>
  [...host.querySelectorAll("section")].find(
    (s) => s.querySelector("h3")?.textContent === title,
  );

test("two rows by role replace the single writing model row", async () => {
  h.info = {
    ...base,
    dictation_model: role({ state: "Ready" }),
    meeting_model: role({ state: "Unloaded" }),
  };
  await render();
  expect(card(M.dictationModel)).toBeTruthy();
  expect(card(M.meetingModel)).toBeTruthy();
  expect(card(M.writer)).toBeUndefined();
  // The speech model keeps its own row.
  expect(card(M.speech)).toBeTruthy();
});

test("each row says when it loads, and names its model file and what it needs", async () => {
  h.info = {
    ...base,
    dictation_model: role({ state: "Ready" }),
    meeting_model: role({ state: "Unloaded" }),
  };
  await render();
  const dictation = card(M.dictationModel)!.textContent!;
  expect(dictation).toContain(M.dictationAbout);
  // t6-vf-203: the status dot itself (the about text says "Loaded" too).
  expect(card(M.dictationModel)!.querySelector(".w-status")?.textContent).toBe(M.loaded);
  expect(dictation).toContain("gemma-4-e4b-it-Q4_K_M.gguf");
  expect(dictation).toContain(
    "Needs 6.0 GB loaded, with a 8192-token context.",
  );
  const meeting = card(M.meetingModel)!.textContent!;
  expect(meeting).toContain(M.meetingAbout);
  expect(meeting).toContain(M.meetingUnloaded);
});

// t6-vf-192: the reason is the core's own error text (an anyhow chain, not user copy), so the
// card labels it as the details under its own words.
test("a model that failed to load says so, with the core's reason as details", async () => {
  const reason = "llama-server did not answer within 180 s";
  h.info = {
    ...base,
    dictation_model: role({ state: "Ready" }),
    meeting_model: role({ state: "Failed", reason }),
  };
  await render();
  const meeting = card(M.meetingModel)!;
  expect(meeting.textContent).toContain(M.failed);
  expect(meeting.querySelector(".ds-error")?.textContent).toBe(
    i18n.t("dictationSettings.models.failedDetails", { reason }),
  );
});

test("a model whose file isn't downloaded says so with the fix", async () => {
  h.info = {
    ...base,
    models_dir: "E:\\AI\\models",
    dictation_model: role({ state: "Unloaded" }, { present: false }),
    meeting_model: role({ state: "Unloaded" }),
  };
  await render();
  const dictation = card(M.dictationModel)!.textContent!;
  expect(dictation).toContain(M.missing);
  expect(dictation).toContain("E:\\AI\\models");
});

test("when both roles use the same file, the notes row says one copy serves both", async () => {
  h.info = {
    ...base,
    dictation_model: role({ state: "Ready" }, { shared: true }),
    meeting_model: role({ state: "Ready" }, { shared: true }),
  };
  await render();
  expect(card(M.meetingModel)!.textContent).toContain(M.shared);
  expect(card(M.dictationModel)!.textContent).not.toContain(M.shared);
});

test("a role the core couldn't read says so instead of guessing", async () => {
  h.info = { ...base, dictation_model: null, meeting_model: null };
  await render();
  expect(card(M.dictationModel)!.textContent).toContain(M.roleUnknown);
  expect(card(M.meetingModel)!.textContent).toContain(M.roleUnknown);
  // t6-vf-199: the model settings are built into the app (recorded.rs include_str!), so the text
  // never sends the user looking for a recorded.toml in the models folder.
  expect(M.roleUnknown).not.toMatch(/recorded\.toml|models folder/i);
});

test("while a model is loading, the page re-reads quietly until it's ready", async () => {
  vi.useFakeTimers();
  let loading = true;
  h.info = () => ({
    ...base,
    dictation_model: role({ state: loading ? "Loading" : "Ready" }),
    meeting_model: role({ state: "Unloaded" }),
  });
  await render();
  expect(card(M.dictationModel)!.textContent).toContain(M.loadingModel);
  const before = h.reads;
  loading = false;
  await act(async () => {
    await vi.advanceTimersByTimeAsync(2000);
  });
  expect(h.reads).toBeGreaterThan(before);
  expect(card(M.dictationModel)!.querySelector(".w-status")?.textContent).toBe(M.loaded);
  // Nothing loading: no more reads.
  const after = h.reads;
  await act(async () => {
    await vi.advanceTimersByTimeAsync(6000);
  });
  expect(h.reads).toBe(after);
});

test("a core without the role fields keeps the single writing model row", async () => {
  h.info = base;
  await render();
  expect(card(M.writer)).toBeTruthy();
  expect(card(M.dictationModel)).toBeUndefined();
  expect(card(M.meetingModel)).toBeUndefined();
});

// The row's status dot alone (its about text can contain the same words).
const rowStatus = (title: string) =>
  card(title)?.querySelector(".w-status")?.textContent;

const loadingThen = (ready: () => boolean) => () => ({
  ...base,
  dictation_model: role({ state: ready() ? "Ready" : "Loading" }),
  meeting_model: role({ state: "Unloaded" }),
});
// One second per act(): React applies the page's state (and re-arms its timer) when each act ends,
// so one long advance would allow a single re-read.
const tick = async (ms: number) => {
  for (let t = 0; t < ms; t += 1000)
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
};

// t6-vf-188: a failed re-read schedules the next one, so the card can't stick on Loading.
test("a failed re-read while loading keeps polling until the model is ready", async () => {
  vi.useFakeTimers();
  let ready = false;
  let failNext = false;
  const next = loadingThen(() => ready);
  h.info = () => {
    if (failNext) {
      failNext = false;
      throw "the core is busy";
    }
    return next();
  };
  await render();
  failNext = true;
  await tick(2000);
  ready = true;
  await tick(2000);
  expect(rowStatus(M.dictationModel)).toBe(M.loaded);
});

// t6-vf-189: work mode loads or frees the dictation model, so switching it re-reads the rows.
test("switching work mode re-reads the models", async () => {
  vi.useFakeTimers();
  let on = true;
  h.info = () => ({
    ...base,
    dictation_model: role({ state: on ? "Ready" : "Unloaded" }),
    meeting_model: role({ state: "Unloaded" }),
  });
  await render();
  expect(rowStatus(M.dictationModel)).toBe(M.loaded);
  on = false;
  const sw = host.querySelector<HTMLElement>('[role="switch"]')!;
  await act(async () => sw.click());
  expect(h.workModeSet).toEqual([{ on: false }]);
  await tick(2000);
  expect(rowStatus(M.dictationModel)).toBe(M.inWorkMode);
});

// t6-vf-198: on a cold start the speech model loads first, so the dictation row can sit at Unloaded
// for well over 10 s after work mode is switched on. The page keeps watching until the row changes.
test("switching work mode on watches the row until it leaves Unloaded, even after a slow start", async () => {
  vi.useFakeTimers();
  h.workMode = false;
  let state: "Unloaded" | "Loading" | "Ready" = "Unloaded";
  h.info = () => ({ ...base, dictation_model: role({ state }), meeting_model: role({ state: "Unloaded" }) });
  await render();
  expect(rowStatus(M.dictationModel)).toBe(M.inWorkMode);
  await act(async () => host.querySelector<HTMLElement>('[role="switch"]')!.click());
  expect(h.workModeSet).toEqual([{ on: true }]);
  // The speech model takes 40 s; the dictation model hasn't started.
  await tick(40_000);
  state = "Loading";
  await tick(4000);
  expect(card(M.dictationModel)!.textContent).toContain(M.loadingModel);
  state = "Ready";
  await tick(4000);
  expect(rowStatus(M.dictationModel)).toBe(M.loaded);
  // Settled: no more reads.
  const after = h.reads;
  await tick(20_000);
  expect(h.reads).toBe(after);
});

test("a work mode switch the row never answers stops watching after about two minutes", async () => {
  vi.useFakeTimers();
  h.workMode = false;
  h.info = () => ({ ...base, dictation_model: role({ state: "Unloaded" }), meeting_model: role({ state: "Unloaded" }) });
  await render();
  await act(async () => host.querySelector<HTMLElement>('[role="switch"]')!.click());
  await tick(130_000);
  const after = h.reads;
  await tick(60_000);
  expect(h.reads).toBe(after);
});

// t6-vf-190: a load that never ends (a hung GPU probe) doesn't keep the page reading every 2 s.
test("a load that never ends is re-read less often after a while", async () => {
  vi.useFakeTimers();
  h.info = loadingThen(() => false);
  await render();
  await tick(3 * 60_000);
  const after3min = h.reads;
  await tick(60_000);
  // Every 2 s would be 30 more reads in a minute; the slow pace is every 10 s.
  expect(h.reads - after3min).toBeLessThanOrEqual(6);
  expect(h.reads - after3min).toBeGreaterThan(0);
});

// t6-vf-193: no reads once the page is gone.
test("leaving the page stops the re-reads", async () => {
  vi.useFakeTimers();
  h.info = loadingThen(() => false);
  await render();
  act(() => root!.unmount());
  root = null;
  const before = h.reads;
  await tick(10_000);
  expect(h.reads).toBe(before);
});

// t6-vf-193, t6-vf-202: a change of state is announced, whole, with the model's name; opening the
// page announces nothing.
const live = (title: string) => card(title)!.querySelector('[aria-live="polite"]');

test("opening the page announces no model's state", async () => {
  h.info = {
    ...base,
    dictation_model: role({ state: "Loading" }),
    meeting_model: role({ state: "Unloaded" }),
  };
  await render();
  for (const title of [M.speech, M.dictationModel, M.meetingModel]) {
    const region = live(title);
    expect(region).toBeTruthy();
    expect(region!.getAttribute("aria-atomic")).toBe("true");
    expect(region!.textContent).toBe("");
  }
});

test("a row's change of state is announced with the model's name", async () => {
  vi.useFakeTimers();
  let ready = false;
  h.info = loadingThen(() => ready);
  await render();
  ready = true;
  await tick(2000);
  const said = live(M.dictationModel)!.textContent!;
  expect(said).toContain(M.dictationModel);
  expect(said).toContain(M.loaded);
});

test("a failed load is announced with its details", async () => {
  vi.useFakeTimers();
  const reason = "llama-server did not answer within 180 s";
  let failed = false;
  h.info = () => ({
    ...base,
    dictation_model: role(failed ? { state: "Failed", reason } : { state: "Loading" }),
    meeting_model: role({ state: "Unloaded" }),
  });
  await render();
  failed = true;
  await tick(2000);
  const said = live(M.dictationModel)!.textContent!;
  expect(said).toContain(M.dictationModel);
  expect(said).toContain(M.failed);
  expect(said).toContain(i18n.t("dictationSettings.models.failedDetails", { reason }));
});

test("while the models are first read, the old writing model card isn't shown", async () => {
  h.info = () => new Promise(() => {});
  await render();
  expect(card(M.writer)).toBeUndefined();
});

test("the shared note shows on the notes row even while it isn't loaded", async () => {
  h.info = {
    ...base,
    dictation_model: role({ state: "Ready" }, { shared: true }),
    meeting_model: role({ state: "Unloaded" }, { shared: true }),
  };
  await render();
  expect(card(M.meetingModel)!.textContent).toContain(M.shared);
});

// d165: the accuracy model (the final pass's Parakeet) and meeting transcription's model (Parakeet
// with Silero) get a card each, in the same style, saying whether they're on this PC. A final pass
// turned off loads no model, so it has no card; a core that doesn't report one shows no card for it.
const ACCURACY = "Accuracy model";
const MEETING_SPEECH = "Meeting transcription";
const byRoleInfo = {
  ...base,
  dictation_model: role({ state: "Ready" }),
  meeting_model: role({ state: "Unloaded" }),
};

test("the accuracy and meeting transcription models each say they're on this PC", async () => {
  h.info = { ...byRoleInfo, final_pass_present: true, meeting_speech_present: true };
  await render();
  const pass = card(ACCURACY);
  const meeting = card(MEETING_SPEECH);
  // t6-vf-202: the state shows on the card; opening the page announces nothing.
  expect(pass?.querySelector(".w-status")?.textContent).toBe("On this PC");
  expect(meeting?.querySelector(".w-status")?.textContent).toBe("On this PC");
  expect(pass?.querySelector('[aria-live="polite"]')?.textContent).toBe("");
  expect(pass?.textContent).not.toContain(M.missing);
});

test("a missing accuracy or meeting transcription model says so with the fix", async () => {
  h.info = { ...byRoleInfo, models_dir: "E:\\AI\\models", final_pass_present: false, meeting_speech_present: false };
  await render();
  for (const title of [ACCURACY, MEETING_SPEECH]) {
    const c = card(title);
    expect(c?.textContent).toContain(M.missing);
    expect(c?.querySelector(".ds-error")?.textContent).toContain("E:\\AI\\models");
  }
});

test("a final pass turned off has no accuracy model card", async () => {
  h.info = { ...byRoleInfo, final_pass_present: null, meeting_speech_present: true };
  await render();
  expect(card(ACCURACY)).toBeUndefined();
  expect(card(MEETING_SPEECH)).toBeTruthy();
});

test("a core that doesn't report them shows neither card", async () => {
  h.info = byRoleInfo;
  await render();
  expect(card(ACCURACY)).toBeUndefined();
  expect(card(MEETING_SPEECH)).toBeUndefined();
});

// vc-hunt-M10: the switch shows what the core says work mode is, never the click ahead of it.
// work_mode_set answers at once; the result comes as the `work-mode` event (any cause).
const workSwitch = () => host.querySelector<HTMLElement>('[role="switch"]')!;
const alerts = () => [...host.querySelectorAll('[role="alert"]')].map((a) => a.textContent).join(" ");
const twoRows = (dictation: State = { state: "Unloaded" }) => ({
  ...base,
  dictation_model: role(dictation),
  meeting_model: role({ state: "Unloaded" }),
});

test("the work mode switch waits for the core before it turns on", async () => {
  h.workMode = false;
  h.onSet = () => {}; // the core hasn't answered yet
  h.info = twoRows();
  await render();
  await act(async () => workSwitch().click());
  expect(h.workModeSet).toEqual([{ on: true }]);
  expect(workSwitch().getAttribute("aria-checked")).toBe("false");
  expect(workSwitch().getAttribute("aria-busy")).toBe("true");
  await act(async () => emitWorkMode("Loading"));
  expect(workSwitch().getAttribute("aria-checked")).toBe("true");
  expect(workSwitch().getAttribute("aria-busy")).not.toBe("true");
  // While the models load, the row says so.
  expect(host.textContent).toContain(i18n.t("dictationSettings.models.workModeStarting"));
  await act(async () => emitWorkMode("On"));
  expect(workSwitch().getAttribute("aria-checked")).toBe("true");
  expect(host.textContent).not.toContain(i18n.t("dictationSettings.models.workModeStarting"));
});

test("a start that fails turns the switch back off and says why", async () => {
  h.workMode = false;
  h.onSet = () => {
    emitWorkMode("Loading");
    emitWorkMode("Off", "the writing model is missing");
  };
  h.info = twoRows();
  await render();
  await act(async () => workSwitch().click());
  expect(workSwitch().getAttribute("aria-checked")).toBe("false");
  expect(alerts()).toContain(
    i18n.t("dictationSettings.models.workModeFailed", { error: "the writing model is missing" }),
  );
});

test("work mode turned off by the idle timer or the tray turns the switch off", async () => {
  h.info = twoRows({ state: "Ready" });
  await render();
  expect(workSwitch().getAttribute("aria-checked")).toBe("true");
  await act(async () => emitWorkMode("Off", null, "Idle"));
  expect(workSwitch().getAttribute("aria-checked")).toBe("false");
  // And back on from the tray.
  await act(async () => emitWorkMode("Loading"));
  expect(workSwitch().getAttribute("aria-checked")).toBe("true");
});

// t6-vf-203: the call itself failing (not the start) leaves the switch where the core has it.
test("a work_mode_set that fails leaves the switch as it was and says why", async () => {
  h.workMode = false;
  h.setFails = "the core is busy";
  h.info = twoRows();
  await render();
  await act(async () => workSwitch().click());
  expect(workSwitch().getAttribute("aria-checked")).toBe("false");
  expect(workSwitch().getAttribute("aria-busy")).not.toBe("true");
  expect(alerts()).toContain(
    i18n.t("dictationSettings.models.workModeOnFailed", { error: "the core is busy" }),
  );
});

test("a switch the core makes no change for settles on what the core reads", async () => {
  vi.useFakeTimers();
  h.workMode = false;
  h.info = twoRows();
  await render();
  // The tray turned work mode on before this page listened; the core has nothing to change.
  h.workMode = true;
  h.onSet = () => {};
  await act(async () => workSwitch().click());
  await tick(5000);
  expect(workSwitch().getAttribute("aria-checked")).toBe("true");
  expect(workSwitch().getAttribute("aria-busy")).not.toBe("true");
});

// t6-vf-200: a failed models read shows its error and retry, not a guess at the text models.
test("when the models can't be read, no text model card is shown", async () => {
  h.info = () => {
    throw "the core is busy";
  };
  await render();
  expect(alerts()).toContain("the core is busy");
  expect(card(M.writer)).toBeUndefined();
  expect(card(M.dictationModel)).toBeUndefined();
  expect(card(M.meetingModel)).toBeUndefined();
  // Nor does the speech card guess.
  expect(card(M.speech)!.textContent).not.toContain(M.inWorkMode);
});

// t6-vf-201: work mode on with the dictation model unloaded (a meeting freed it): the row doesn't
// say it loads in work mode, which is on.
test("with work mode on, an unloaded dictation model says Not loaded", async () => {
  h.info = twoRows();
  await render();
  expect(rowStatus(M.dictationModel)).toBe(M.notLoaded);
});

test("with work mode off, an unloaded dictation model says it loads in work mode", async () => {
  h.workMode = false;
  h.info = twoRows();
  await render();
  expect(rowStatus(M.dictationModel)).toBe(M.inWorkMode);
});

test("the dictation model's about text says when a meeting frees it and when it comes back", () => {
  // Rule 3: dictating in a meeting loads it if there's memory; 5 minutes unused frees it again.
  expect(M.dictationAbout).toMatch(/5 minutes/);
  expect(M.dictationAbout).toMatch(/memory/);
  // Rule 4: it loads again when the meeting's notes are done.
  expect(M.dictationAbout).toMatch(/notes are done/);
});

// t6-vf-203: a re-read that never answers doesn't stop the page re-reading.
test("a re-read that never answers is given up on, and the next one runs", async () => {
  vi.useFakeTimers();
  let n = 0;
  h.info = () => {
    n++;
    if (n === 1) return twoRows({ state: "Loading" });
    if (n === 2) return new Promise(() => {});
    return twoRows({ state: "Ready" });
  };
  await render();
  await tick(2000);
  expect(n).toBe(2);
  await tick(30_000);
  expect(rowStatus(M.dictationModel)).toBe(M.loaded);
});

// t6-vf-203: the page's first read answering after a newer re-read doesn't put the old rows back.
test("an older models reply never replaces a newer one", async () => {
  vi.useFakeTimers();
  let answerFirst: (v: unknown) => void = () => {};
  let n = 0;
  h.info = () => {
    n++;
    if (n === 1) return new Promise((r) => (answerFirst = r));
    return twoRows();
  };
  await render();
  // Work mode off from this page: its re-read answers before the first read does.
  await act(async () => workSwitch().click());
  await tick(2000);
  expect(rowStatus(M.dictationModel)).toBe(M.inWorkMode);
  await act(async () => answerFirst(twoRows({ state: "Ready" })));
  await tick(1000);
  expect(rowStatus(M.dictationModel)).toBe(M.inWorkMode);
});

// t6-vf-187/203: a re-read that hands back the very same object keeps the page re-reading.
test("a re-read answering with the same object keeps polling", async () => {
  vi.useFakeTimers();
  const loading = twoRows({ state: "Loading" });
  let reply: unknown = loading;
  h.info = () => reply;
  await render();
  const before = h.reads;
  await tick(6000);
  expect(h.reads - before).toBeGreaterThanOrEqual(3);
  reply = twoRows({ state: "Ready" });
  await tick(2000);
  expect(rowStatus(M.dictationModel)).toBe(M.loaded);
});

// vc-hunt-M10: the page's first work_mode_get answering after a work-mode event is older than the
// event, so it never puts the switch back.
test("a work-mode event before the first read's answer wins over that older answer", async () => {
  let answer: (on: boolean) => void = () => {};
  h.getWorkMode = () => new Promise((r) => (answer = r));
  h.info = twoRows();
  await render();
  // The tray turns work mode on while the page's read is on its way; the read was asked before.
  await act(async () => emitWorkMode("Loading"));
  await act(async () => answer(false));
  expect(workSwitch().getAttribute("aria-checked")).toBe("true");
  await act(async () => emitWorkMode("On"));
  expect(workSwitch().getAttribute("aria-checked")).toBe("true");
});
