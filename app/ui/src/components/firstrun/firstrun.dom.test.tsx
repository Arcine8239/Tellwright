// @vitest-environment happy-dom
// First run rendered in a real DOM (happy-dom): effects run, buttons are clicked, events arrive.
// These cover what server rendering can't (t9-vf-15b): the work-mode button's outcomes, finishing,
// and the meter hook's start/stop order on a restart.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";
import { readFileSync } from "node:fs";
import { join } from "node:path";

type Handler = (e: { payload: unknown }) => void;
const h = vi.hoisted(() => {
  const calls: string[] = [];
  const listeners = new Map<string, Handler[]>();
  const add = (name: string, fn: Handler) => {
    listeners.set(name, [...(listeners.get(name) ?? []), fn]);
    return () => listeners.set(name, (listeners.get(name) ?? []).filter((f) => f !== fn));
  };
  const cmds: Record<string, unknown> = {};
  /** What get_keybinds answers. ipc takes each command as it loads, so this one is here from the start. */
  const binds = { list: [] as { action: string; binding: string }[] };
  cmds.getKeybinds = async () => ({ status: "ok", data: binds.list });
  const settings: Record<string, unknown> = {};
  /** Event names whose listen() rejects, as it does outside Tauri (t9-vf-84). */
  const failListen = new Set<string>();
  /** Event name to the ms its listen() takes to register, as the real one's round trip does (t9-vf-109). */
  const slowListen = new Map<string, number>();
  return { calls, listeners, add, cmds, settings, failListen, slowListen, binds };
});

vi.mock("@/bindings", () => {
  const ev = (name: string) => ({ listen: async (fn: Handler) => h.add(name, fn) });
  return {
    commands: h.cmds,
    // D1-FLOW: the old recording-state and transcription-complete events are gone; a dictation is
    // followed through the overlay event (Show, Live, Inserted, Error, Hide).
    events: { overlay: ev("overlay"), noticesChanged: ev("notices-changed") },
  };
});
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, fn: Handler) => {
    if (h.failListen.has(name)) throw new Error("no tauri");
    const wait = h.slowListen.get(name);
    if (wait) await new Promise((r) => setTimeout(r, wait));
    return h.add(name, fn);
  },
}));
vi.mock("@/hooks/useSettings", () => ({
  useSettings: () => ({
    getSetting: (k: string) => h.settings[k],
    updateSetting: async (k: string, v: unknown) => {
      h.calls.push(`updateSetting(${k},${String(v)})`);
    },
  }),
}));

import { freshProgress, useFirstRun } from "./firstrunStore";
import { DoneStep, KeybindStep, MicrophoneStep, ModelsStep, tryWorkMode } from "./screens";
import { FirstRun } from "./FirstRun";
import { resetMeterQueue } from "./useFirstRunBackend";
import { useNoticeStore } from "@/stores/noticeStore";
import { registerSectionOpener } from "@/app/sectionNav";

const ok = (data: unknown = null) => ({ status: "ok", data });

beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({
    resources: { en: { translation: en } },
    lng: "en",
    interpolation: { escapeValue: false },
    react: { useSuspense: false },
  });
});

let root: Root | null = null;
let host: HTMLElement;

beforeEach(() => {
  h.calls.length = 0;
  h.listeners.clear();
  h.failListen.clear();
  h.slowListen.clear();
  for (const k of Object.keys(h.cmds)) delete h.cmds[k];
  for (const k of Object.keys(h.settings)) delete h.settings[k];
  Object.assign(h.cmds, {
    getWindowsMicrophonePermissionStatus: async () => ({ supported: true, overall_access: "allowed", desktop_app_access: "allowed", device_access: "allowed", app_access: "allowed" }),
    getAvailableMicrophones: async () => ok([{ index: "0", name: "USB mic", is_default: true }]),
    getSelectedMicrophone: async () => ok("default"),
    setSelectedMicrophone: async () => ok(),
    openMicrophonePrivacySettings: async () => ok(),
    initializeEnigo: async () => ok(),
    initializeShortcuts: async () => ok(),
    completeOnboarding: async () => (h.calls.push("completeOnboarding"), ok()),
  });
  h.binds.list = [{ action: "dictation", binding: "ctrl+alt+d" }];
  resetMeterQueue();
  useFirstRun.setState({ ...freshProgress(), tryState: "off", micCheck: "untested" });
});

afterEach(async () => {
  if (root) await act(async () => root!.unmount());
  root = null;
  host?.remove();
});

async function mount(el: React.ReactElement) {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  await act(async () => root!.render(el));
}
const flush = (ms = 0) => act(async () => void (await new Promise((r) => setTimeout(r, ms))));
const text = () => host.textContent ?? "";
const button = (label: string) => {
  const b = [...host.querySelectorAll("button")].find((x) => x.textContent?.includes(label));
  if (!b) throw new Error(`no button "${label}" in: ${text()}`);
  return b;
};
const click = async (label: string) => {
  await act(async () => button(label).click());
  await flush();
};
const emitAll = (name: string, payload: unknown) => {
  for (const fn of h.listeners.get(name) ?? []) fn({ payload });
};
const done = () => <DoneStep next={() => {}} back={() => {}} onFinish={() => {}} saving={false} saveFailed={false} />;

// A fresh install said "Press Ctrl Space", the old settings field's key, which nothing registers.
describe("The keys first run names", () => {
  const caps = () => [...host.querySelectorAll(".w-kbd-group")].map((k) => k.getAttribute("aria-label"));
  const keybindStep = () => <KeybindStep next={() => {}} back={() => {}} />;
  const again = async (el: React.ReactElement) => {
    await act(async () => root!.unmount());
    host.remove();
    await mount(el);
    await flush();
  };
  beforeEach(() => {
    h.settings.bindings = { transcribe: { current_binding: "ctrl+space" } };
  });

  it("are the registered ones, on the Keybind step and All set", async () => {
    await mount(keybindStep());
    await flush();
    expect(caps()).toEqual(["Ctrl plus Alt plus D", "Enter", "Ctrl plus Alt plus D"]);
    await again(done());
    expect(caps()).toContain("Ctrl plus Alt plus D");
    expect(text()).not.toContain("Space");
  });

  it("with none known, the sentences go without one", async () => {
    h.binds.list = [];
    await mount(keybindStep());
    await flush();
    expect(caps()).toEqual(["Enter"]);
    expect(text()).toContain("Your dictation key");
    await again(done());
    expect(caps()).toEqual([]);
    expect(text()).toContain("Press your dictation key in any text box to start.");
    expect(text()).not.toContain("Ctrl");
  });
});

// t9-vf-30 / 15b: these click the real button; mapping a missing or refused work_mode_set to "on" fails them.
describe("All set: Turn on work mode and try it", () => {
  it("no work_mode_set in this build: says so and how, no try box, work mode stays off", async () => {
    await mount(done());
    await click("Turn on work mode and try it");
    expect(text()).toContain("Work mode can't be turned on from setup in this build.");
    expect(host.querySelector("#fr-practice")).toBeNull();
    expect(text()).toContain("Off until you turn it on");
    expect(text()).not.toContain("On now");
  });

  it("work_mode_set refuses: says so with Try again, no try box, stays off", async () => {
    h.cmds.workModeSet = async () => ({ status: "error", error: "no model" });
    await mount(done());
    await click("Turn on work mode and try it");
    expect(text()).toContain("Couldn't turn on work mode. Try again, or turn it on from the tray.");
    expect(button("Turn on work mode and try it")).toBeTruthy();
    expect(host.querySelector("#fr-practice")).toBeNull();
    expect(text()).not.toContain("On now");
  });

  // t9-vf-65: while the core says Loading, the screen says so; "On now" and the box wait for On.
  it("work_mode_set accepted: loading first, then the try box and 'On now' only at On", async () => {
    h.cmds.workModeSet = async (on: unknown) => (h.calls.push(`workModeSet(${String(on)})`), ok());
    await mount(done());
    await act(async () => button("Turn on work mode and try it").click());
    await flush();
    emitAll("work-mode", { state: "Loading", cause: "Manual" });
    await flush();
    expect(h.calls).toContain("workModeSet(true)");
    expect(text()).toContain("Loading the models…");
    expect(text()).not.toContain("On now");
    expect(host.querySelector("#fr-practice")).toBeNull();
    emitAll("work-mode", { state: "On", cause: "Manual" });
    await flush();
    expect(host.querySelector("#fr-practice")).not.toBeNull();
    expect(text()).toContain("On now");
    // t9-vf-68 / 52: the dictating pill shows words, no level bars.
    emitAll("overlay", { type: "Show", placement: "none", rect: null });
    await flush();
    expect(text()).toContain("Listening");
    expect(host.querySelector(".w-wave, .w-line")).toBeNull();
  });

  // runtime-2 388d4b3: the Off after a failed start carries the reason.
  it("a failed start shows the core's reason", async () => {
    h.cmds.workModeSet = async () => ok();
    await mount(done());
    await act(async () => button("Turn on work mode and try it").click());
    await flush();
    emitAll("work-mode", { state: "Loading", cause: "Manual", error: null });
    emitAll("work-mode", { state: "Off", cause: "Manual", error: "the writing model is missing" });
    await flush();
    expect(text()).toContain("Couldn't turn on work mode: the writing model is missing.");
    expect(host.querySelector("#fr-practice")).toBeNull();
  });

  it("loading that falls back to Off says it couldn't turn on", async () => {
    h.cmds.workModeSet = async () => ok();
    await mount(done());
    await act(async () => button("Turn on work mode and try it").click());
    await flush();
    emitAll("work-mode", { state: "Loading", cause: "Manual" });
    emitAll("work-mode", { state: "Off", cause: "Manual" });
    await flush();
    expect(text()).toContain("Couldn't turn on work mode.");
    expect(host.querySelector("#fr-practice")).toBeNull();
  });
});

// t9-vf-23b: autostart (and the idle choice) are written only after first run is marked complete.
// t9-vf-84: All set follows the work-mode event; with no event channel it still opens, and nothing is left unhandled.
describe("All set: no event channel", () => {
  it("a work-mode listen that rejects is no unhandled rejection", async () => {
    const seen: unknown[] = [];
    const on = (e: unknown) => void seen.push(e);
    process.on("unhandledRejection", on);
    try {
      h.failListen.add("work-mode");
      await mount(done());
      await flush(20);
      expect(seen).toEqual([]);
      expect(text()).toContain("Turn on work mode and try it");
    } finally {
      process.off("unhandledRejection", on);
    }
  });
});

describe("Finishing", () => {
  it("a failed completion writes nothing and says so", async () => {
    h.cmds.completeOnboarding = async () => (h.calls.push("completeOnboarding"), { status: "error", error: "disk full" });
    useFirstRun.getState().go("done");
    const onComplete = vi.fn();
    await mount(<FirstRun onComplete={onComplete} />);
    await click("Start using Tellwright");
    expect(text()).toContain("Tellwright couldn't save your setup. Try again; your choices are kept.");
    expect(h.calls).toEqual(["completeOnboarding"]);
    expect(onComplete).not.toHaveBeenCalled();
  });

  it("a completed first run then saves start with Windows (on by default) and opens the app", async () => {
    h.cmds.workModeIdleSet = async (v: unknown) => (h.calls.push(`workModeIdleSet(${String(v)})`), ok());
    useFirstRun.getState().go("done");
    const onComplete = vi.fn();
    await mount(<FirstRun onComplete={onComplete} />);
    await click("Start using Tellwright");
    // t9-vf-63: the idle choice too is saved only after completion.
    expect(h.calls).toEqual(["completeOnboarding", "updateSetting(autostart_enabled,true)", "workModeIdleSet(30)"]);
    expect(onComplete).toHaveBeenCalledTimes(1);
    expect(useNoticeStore.getState().local).toEqual([]);
  });

  it("an idle choice the core didn't take is said in a notice that opens where to set it (vc-hunt-L6)", async () => {
    h.cmds.workModeIdleSet = async () => ({ status: "error", error: "database is locked" });
    const opened: unknown[][] = [];
    const unregister = registerSectionOpener((...a) => opened.push(a));
    useFirstRun.getState().go("done");
    const onComplete = vi.fn();
    await mount(<FirstRun onComplete={onComplete} />);
    await click("Start using Tellwright");
    expect(onComplete).toHaveBeenCalledTimes(1);
    const [notice, ...more] = useNoticeStore.getState().local;
    expect(more).toEqual([]);
    expect(notice).toMatchObject({
      level: "warning",
      title: en.firstrun.idleNotSaved.title,
      detail: en.firstrun.idleNotSaved.detail,
      kept: true,
    });
    expect(notice.action?.label).toBe(en.firstrun.idleNotSaved.open);
    notice.action?.onClick();
    expect(opened).toEqual([["dictation", "models"]]);
    unregister();
    useNoticeStore.setState({ local: [], toasts: [] });
  });

  // vc-auto-L3: the card is hidden in a portable copy (d175), but atLogin kept its default true.
  it("a portable copy saves start with Windows off (vc-auto-L3)", async () => {
    h.cmds.isPortable = async () => true;
    h.cmds.workModeIdleSet = async () => ok();
    useFirstRun.getState().go("done");
    const onComplete = vi.fn();
    await mount(<FirstRun onComplete={onComplete} />);
    await flush();
    await click("Start using Tellwright");
    expect(h.calls).toContain("updateSetting(autostart_enabled,false)");
    expect(h.calls).not.toContain("updateSetting(autostart_enabled,true)");
    expect(onComplete).toHaveBeenCalledTimes(1);
  });
});

// t9-vf-31 / 50 / 32 at the hook: a saved microphone replaces the default right after mount,
// restarting the meter. The old stop must go through before the new start, and only mic-meter is heard.
describe("Microphone step meter", () => {
  it("restarts in order, hears mic-meter only, records the result, and stops on leaving", async () => {
    h.cmds.getSelectedMicrophone = async () => {
      await new Promise((r) => setTimeout(r, 20));
      return ok("0"); // the saved mic is its id since t6-23
    };
    h.cmds.micLevelStart = async (device: unknown) => (h.calls.push(`start(${String(device)})`), ok());
    h.cmds.micLevelStop = async () => (h.calls.push("stop"), ok());
    await mount(<MicrophoneStep next={() => {}} back={() => {}} />);
    await flush(40);
    await flush();
    // vc-dfresh-L1: the meter waits for the list, so the saved mic is the first one started.
    expect(h.calls).toEqual(["start(0)"]);
    const select = host.querySelector("select") as HTMLSelectElement;
    await act(async () => {
      select.value = ""; // back to the Windows default
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await flush(10);
    expect(h.calls).toEqual(["start(0)", "stop", "start(null)"]);
    expect(h.listeners.has("mic-level")).toBe(false);
    expect(h.listeners.get("mic-meter")?.length).toBe(1);
    await act(async () => h.listeners.get("mic-meter")![0]({ payload: 0.5 }));
    expect(text()).toContain("Hearing you");
    expect(useFirstRun.getState().micCheck).toBe("heard");
    await act(async () => root!.unmount());
    root = null;
    await flush();
    expect(h.calls[h.calls.length - 1]).toBe("stop");
  });
});

// d175 (Q2): a portable copy never touches the login entry (vc-hunt-L8), so All set doesn't offer
// start with Windows there; an installed copy still does, on by default.
describe("All set: start with Windows", () => {
  const boot = () => host.querySelector("#fr-boot");
  it("a portable copy doesn't offer it", async () => {
    h.cmds.isPortable = async () => true;
    await mount(done());
    await flush();
    expect(boot()).toBeNull();
    expect(text()).not.toContain(en.firstrun.done.bootTitle);
  });

  it("an installed copy offers it, on", async () => {
    h.cmds.isPortable = async () => false;
    await mount(done());
    await flush();
    expect(boot()?.textContent).toBe(en.firstrun.done.bootTitle);
    expect(host.querySelector('[aria-labelledby="fr-boot"] [role="switch"]')?.getAttribute("aria-checked")).toBe("true");
  });
});

// t9-vf-60: the All set rows, rendered. A bare tick on Dictation (or the mic) must fail these.
describe("All set rows", () => {
  const toneOfRow = (label: string) => {
    const row = [...host.querySelectorAll(".fr-row")].find((r) => r.querySelector("strong")?.textContent === label);
    if (!row) throw new Error(`no row ${label}`);
    return row.querySelector(".fr-tick")?.getAttribute("data-tone") ?? "ok";
  };
  it("nothing checked: Microphone, Dictation and Models are not ticked", async () => {
    await mount(done());
    await flush();
    expect(toneOfRow("Microphone")).toBe("idle");
    expect(toneOfRow("Dictation")).toBe("idle");
    expect(toneOfRow("Models")).toBe("idle");
  });
  it("mic heard and every model present: Microphone, Dictation and Models are ticked", async () => {
    // d165: the core also reports the accuracy and meeting transcription models.
    h.cmds.modelsInfo = async () =>
      ok({ speech_present: true, writer_present: true, final_pass_present: true, meeting_speech_present: true });
    useFirstRun.getState().setMicCheck("heard");
    await mount(done());
    await flush();
    expect(toneOfRow("Microphone")).toBe("ok");
    expect(toneOfRow("Dictation")).toBe("ok");
    expect(toneOfRow("Models")).toBe("ok");
  });
  // d165: All set's Models row covers the accuracy model (when the final pass is on) and meeting
  // transcription's model too, in the same words as the Models step.
  const modelsRowText = () =>
    [...host.querySelectorAll(".fr-row")].find((r) => r.querySelector("strong")?.textContent === "Models")?.textContent ?? "";
  it("a missing accuracy model warns on Models, and dictation still counts as ready", async () => {
    h.cmds.modelsInfo = async () =>
      ok({ speech_present: true, writer_present: true, final_pass_present: false, meeting_speech_present: true });
    useFirstRun.getState().setMicCheck("heard");
    await mount(done());
    await flush();
    expect(toneOfRow("Models")).toBe("warn");
    expect(modelsRowText()).toContain("dictation uses the live words");
    expect(toneOfRow("Dictation")).toBe("ok");
  });
  it("a missing meeting transcription model warns on Models", async () => {
    h.cmds.modelsInfo = async () =>
      ok({ speech_present: true, writer_present: true, final_pass_present: true, meeting_speech_present: false });
    await mount(done());
    await flush();
    expect(toneOfRow("Models")).toBe("warn");
    expect(modelsRowText()).toContain("meetings get no transcript");
  });
  it("a final pass turned off needs no model: every other model present is a tick", async () => {
    h.cmds.modelsInfo = async () =>
      ok({ speech_present: true, writer_present: true, final_pass_present: null, meeting_speech_present: true });
    await mount(done());
    await flush();
    expect(toneOfRow("Models")).toBe("ok");
    expect(modelsRowText()).not.toMatch(/\bboth\b/);
  });
  it("a silent mic warns on Microphone and Dictation", async () => {
    h.cmds.modelsInfo = async () => ok({ speech_present: true, writer_present: true });
    useFirstRun.getState().setMicCheck("silent");
    await mount(done());
    await flush();
    expect(toneOfRow("Microphone")).toBe("warn");
    expect(toneOfRow("Dictation")).toBe("warn");
  });
});

// t9-vf-61 / 62 / 68 (17b): "heard" belongs to one microphone, and holds through a pause.
describe("Microphone step: one mic's result never speaks for another", () => {
  it("holds 'Hearing you' through a pause; switching mics resets to untested and silence", async () => {
    h.cmds.getAvailableMicrophones = async () =>
      ok([
        { index: "0", name: "USB mic", is_default: true },
        { index: "1", name: "Webcam mic", is_default: false },
      ]);
    h.cmds.micLevelStart = async () => ok();
    h.cmds.micLevelStop = async () => ok();
    await mount(<MicrophoneStep next={() => {}} back={() => {}} />);
    await flush(10);
    emitAll("mic-meter", 0.5);
    await flush();
    emitAll("mic-meter", 0);
    await flush();
    expect(text()).toContain("Hearing you");
    expect(useFirstRun.getState().micCheck).toBe("heard");
    const select = host.querySelector("select") as HTMLSelectElement;
    await act(async () => {
      select.value = "1"; // the option's value is the device id (t6-23)
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await flush(10);
    expect(useFirstRun.getState().micCheck).toBe("untested");
    emitAll("mic-meter", 0);
    await flush();
    expect(text()).not.toContain("Hearing you");
  });

  // With no microphone there is nothing to test, so no meter asks to be spoken to.
  it("with no microphone, shows the warning and no level test", async () => {
    h.cmds.getAvailableMicrophones = async () => ok([]);
    h.cmds.micLevelStart = async () => ok();
    h.cmds.micLevelStop = async () => ok();
    await mount(<MicrophoneStep next={() => {}} back={() => {}} />);
    await flush(10);
    expect(text()).toContain(en.firstrun.mic.none);
    // Orchestrator, option A: the words must hold for an empty list and a failed one alike.
    expect(text()).toContain("Tellwright couldn't find a microphone.");
    expect(text()).not.toContain(en.firstrun.mic.status.waiting);
    expect(text()).not.toContain(en.firstrun.mic.hint);
  });

  // Orchestrator, option A: a list that fails to load says the same true thing, and tests nothing.
  it("when the microphone list fails to load, says none was found and starts no meter", async () => {
    h.cmds.getAvailableMicrophones = async () => ({ status: "error", error: "device enumeration failed" });
    h.cmds.micLevelStart = async () => (h.calls.push("start"), ok());
    h.cmds.micLevelStop = async () => ok();
    await mount(<MicrophoneStep next={() => {}} back={() => {}} />);
    await flush(10);
    expect(text()).toContain("Tellwright couldn't find a microphone.");
    expect(text()).not.toContain("Windows lists");
    expect(h.calls).not.toContain("start");
  });

  // Orchestrator (b): "Plug one in and it appears here" is true. Only intervals are faked, so the
  // promise flushes still run on real time.
  it("a microphone plugged in later appears, its level test starts, and the list stops being read", async () => {
    let reads = 0;
    h.cmds.getAvailableMicrophones = async () =>
      ++reads < 3 ? ok([]) : ok([{ index: "0", name: "USB mic", is_default: true }]);
    h.cmds.micLevelStart = async (device: unknown) => (h.calls.push(`start(${String(device)})`), ok());
    h.cmds.micLevelStop = async () => ok();
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    try {
      await mount(<MicrophoneStep next={() => {}} back={() => {}} />);
      await flush(10);
      expect(text()).toContain("Tellwright couldn't find a microphone.");
      await act(async () => void vi.advanceTimersByTime(2000));
      await flush(10);
      expect(reads).toBe(2);
      expect(text()).toContain("Tellwright couldn't find a microphone.");
      expect(h.calls).toEqual([]);
      await act(async () => void vi.advanceTimersByTime(2000));
      await flush(10);
      expect(reads).toBe(3);
      expect(text()).not.toContain("Tellwright couldn't find a microphone.");
      expect(host.querySelector("select")?.textContent).toContain("USB mic");
      expect(h.calls).toEqual(["start(null)"]);
      await act(async () => void vi.advanceTimersByTime(10000));
      await flush(10);
      expect(reads).toBe(3);
    } finally {
      vi.useRealTimers();
    }
  });

  it("while none is listed it keeps reading, and leaves no timer behind when the step closes", async () => {
    let reads = 0;
    h.cmds.getAvailableMicrophones = async () => (reads++, ok([]));
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    try {
      await mount(<MicrophoneStep next={() => {}} back={() => {}} />);
      await flush(10);
      // One tick at a time, each read finishing before the next, as in the app: a single 4000 ms
      // jump fires both ticks at once and the second is skipped while the first is still reading.
      for (let tick = 0; tick < 2; tick++) {
        await act(async () => void vi.advanceTimersByTime(2000));
        await flush(10);
      }
      expect(reads).toBe(3);
      await act(async () => root!.unmount());
      root = null;
      expect(vi.getTimerCount()).toBe(0);
      await act(async () => void vi.advanceTimersByTime(10000));
      await flush(10);
      expect(reads).toBe(3);
    } finally {
      vi.useRealTimers();
    }
  });

  // vc-dfresh-L1: in the real app a start with no microphone fails, and its "couldn't open" warning
  // stacked under "no microphones". The list comes back after the start has failed, as it can there.
  it("with no microphone, never starts the meter, so no failed start warns too", async () => {
    h.cmds.getAvailableMicrophones = async () => {
      await new Promise((r) => setTimeout(r, 20));
      return ok([]);
    };
    h.cmds.micLevelStart = async () => (h.calls.push("start"), { status: "error", error: "no input device" });
    h.cmds.micLevelStop = async () => ok();
    await mount(<MicrophoneStep next={() => {}} back={() => {}} />);
    await flush(40);
    await flush();
    expect(text()).toContain(en.firstrun.mic.none);
    expect(h.calls).not.toContain("start");
    expect(text()).not.toContain(en.firstrun.mic.problem.failed);
    expect(useFirstRun.getState().micCheck).toBe("untested");
  });

  // vc-hunt-M14: the core's list always starts with its own "Default" entry (commands/audio.rs).
  // It is the Windows default, not a microphone, so first run counts it as nothing, as Settings does.
  const CORE_DEFAULT = { index: "default", name: "Default", is_default: true };
  const options = () => [...(host.querySelector("select#fr-mic") as HTMLSelectElement).options].map((o) => [o.value, o.textContent]);

  it("the core's Default entry alone is no microphone: the warning shows, the list is read again, and a mic plugged in later is tested", async () => {
    const usb = { index: "{0.0.1.00000000}.{aaaa}", name: "USB mic", is_default: false };
    let reads = 0;
    h.cmds.getAvailableMicrophones = async () => (++reads < 3 ? ok([CORE_DEFAULT]) : ok([CORE_DEFAULT, usb]));
    h.cmds.micLevelStart = async (device: unknown) => (h.calls.push(`start(${String(device)})`), ok());
    h.cmds.micLevelStop = async () => ok();
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    try {
      await mount(<MicrophoneStep next={() => {}} back={() => {}} />);
      await flush(10);
      expect(text()).toContain(en.firstrun.mic.none);
      expect(text()).not.toContain(en.firstrun.mic.status.waiting);
      expect(h.calls).toEqual([]);
      await act(async () => void vi.advanceTimersByTime(2000));
      await flush(10);
      expect(reads).toBe(2);
      expect(text()).toContain(en.firstrun.mic.none);
      await act(async () => void vi.advanceTimersByTime(2000));
      await flush(10);
      expect(reads).toBe(3);
      expect(text()).not.toContain(en.firstrun.mic.none);
      expect(options()).toEqual([
        ["", "Windows default"],
        [usb.index, "USB mic"],
      ]);
      expect(h.calls).toEqual(["start(null)"]);
      await act(async () => void vi.advanceTimersByTime(10000));
      await flush(10);
      expect(reads).toBe(3);
    } finally {
      vi.useRealTimers();
    }
  });

  it("the core's Default entry and a real mic: one default choice, then the mic", async () => {
    const usb = { index: "{0.0.1.00000000}.{aaaa}", name: "USB mic", is_default: false };
    h.cmds.getAvailableMicrophones = async () => ok([CORE_DEFAULT, usb]);
    h.cmds.micLevelStart = async (device: unknown) => (h.calls.push(`start(${String(device)})`), ok());
    h.cmds.micLevelStop = async () => ok();
    await mount(<MicrophoneStep next={() => {}} back={() => {}} />);
    await flush(10);
    expect(options()).toEqual([
      ["", "Windows default"],
      [usb.index, "USB mic"],
    ]);
    expect(text()).not.toContain(en.firstrun.mic.none);
    expect(h.calls).toEqual(["start(null)"]);
  });
});

// t9 onboarding-tryit: the practice box teaches the real D1-FLOW take as planner #39's lesson (the
// keybind is a toggle), scored on the core's overlay events only: Show, Live, the context
// (ContextStart / ContextConfirmed), the draft (DraftChunk / DraftDone), Inserted, Hide, Error.
describe("Practice box", () => {
  /** All set with work mode on and the box showing. */
  const practice = async () => {
    h.cmds.workModeSet = async () => ok();
    await mount(done());
    await act(async () => button("Turn on work mode and try it").click());
    await flush();
    emitAll("work-mode", { state: "On", cause: "Manual" });
    await flush();
    expect(host.querySelector("#fr-practice")).not.toBeNull();
  };
  const overlay = async (payload: Record<string, unknown>) => {
    emitAll("overlay", payload);
    await flush();
  };
  const SHOW = { type: "Show", placement: "none", rect: null };
  const steps = () => [...host.querySelectorAll(".fr-take li")].map((li) => li.getAttribute("data-state"));
  const status = () => host.querySelector('[role="status"]')?.textContent ?? "";
  const finish = () => button("Start using Tellwright") as HTMLButtonElement;

  it("teaches planner #39's lesson before a take: press the keybind first", async () => {
    await practice();
    expect(text()).toContain("Press Ctrl+Alt+D.");
    expect(text()).toContain("Say a sentence. Your words show on the pill as you talk.");
    expect(text()).toContain("say “hey whisper” and what it's for, like “an email to Sam”, then press Enter.");
    expect(text()).toContain("Optional");
    expect(text()).toContain("Keep talking, then press Enter for the draft.");
    expect(text()).toContain("Press Enter, or click Accept, to put it in.");
    expect(text()).toContain("Press Ctrl+Alt+D again at any point to cancel. Nothing is typed.");
    expect(steps()).toEqual(["now", "todo", "optional", "todo", "todo"]);
  });

  it("one take: Listening, words, the draft, then Enter puts it in", async () => {
    await practice();
    await overlay(SHOW);
    expect(status()).toBe("Listening…");
    expect(steps()).toEqual(["done", "now", "optional", "todo", "todo"]);
    // The core's own overlay shows over the box, so the box draws no pill or bars of its own.
    expect(host.querySelector(".fr-pill-spot")).toBeNull();
    expect(host.querySelector(".w-wave, .w-line")).toBeNull();

    await overlay({ type: "Live", done: "can we move", partial: "the review" });
    expect(status()).toBe("Listening…");
    expect(steps()).toEqual(["done", "done", "optional", "now", "todo"]);
    await overlay({ type: "DraftChunk", text: "Can we move" });
    expect(status()).toBe("Writing your draft…");
    expect(steps()).toEqual(["done", "done", "optional", "done", "todo"]);
    await overlay({ type: "DraftDone", missing: [] });
    expect(status()).toBe("Draft ready. Press Enter, or click Accept, to put it in.");
    expect(steps()).toEqual(["done", "done", "optional", "done", "now"]);

    await overlay({ type: "Inserted", via: "typed" });
    await overlay({ type: "Hide" });
    expect(text()).toContain("Put in. That's dictation, in any app with a text box.");
    expect(steps()).toEqual(["done", "done", "optional", "done", "done"]);
  });

  it('"hey whisper": the context line lights, Enter adds it, and dictation goes on', async () => {
    await practice();
    await overlay(SHOW);
    await overlay({ type: "Live", done: "can we move", partial: "" });
    await overlay({ type: "ContextStart" });
    expect(steps()).toEqual(["done", "done", "now", "todo", "todo"]);
    expect(status()).toBe("Say what it's for, then press Enter.");
    await overlay({ type: "Context", text: "an email to Sam" });
    await overlay({ type: "ContextConfirmed" });
    expect(steps()).toEqual(["done", "done", "done", "now", "todo"]);
    expect(status()).toBe("Context added. Keep talking, then press Enter.");
  });

  it("pressing the keybind again cancels: nothing was typed, and the next take starts over", async () => {
    await practice();
    await overlay(SHOW);
    await overlay({ type: "Live", done: "hello", partial: "" });
    await overlay({ type: "Hide" });
    expect(text()).toContain("Cancelled. Nothing was typed. Press Ctrl+Alt+D to try again.");
    expect(steps()).toEqual(["now", "todo", "optional", "todo", "todo"]);
    await overlay(SHOW);
    expect(text()).not.toContain("Cancelled.");
    expect(status()).toBe("Listening…");
  });

  it("an error says what stopped it and how to fix it", async () => {
    await practice();
    await overlay(SHOW);
    await overlay({ type: "Error", message: "mic_permission" });
    await overlay({ type: "Hide" });
    expect(text()).toContain("Tellwright can't use the microphone.");
    expect(text()).toContain("Turn on microphone access for desktop apps");
    expect(steps()).toEqual(["now", "todo", "optional", "todo", "todo"]);
  });

  it("an error the overlay has no copy for still shows the core's words", async () => {
    await practice();
    await overlay(SHOW);
    await overlay({ type: "Error", message: "the speech model stopped" });
    expect(text()).toContain("Something stopped this dictation.");
    expect(text()).toContain("the speech model stopped");
  });

  it("put on the clipboard instead: says so and how to paste", async () => {
    await practice();
    await overlay(SHOW);
    await overlay({ type: "DraftDone", missing: [] });
    await overlay({ type: "Inserted", via: "clipboard" });
    expect(text()).toContain("Tellwright couldn't type here, so it's on the clipboard. Press Ctrl+V to paste it.");
  });

  // t9-vf-102: the core's error card can still finish the take; the box scores how it ends.
  it("after an error, Try again rewrites and Enter puts it in: scored as done", async () => {
    await practice();
    await overlay(SHOW);
    await overlay({ type: "Live", done: "can we move", partial: "" });
    await overlay({ type: "Show", placement: "centered", rect: null });
    await overlay({ type: "Error", message: "model_failed" });
    expect(host.querySelector('[role="alert"]')).not.toBeNull();
    await overlay({ type: "Loading" });
    expect(status()).toBe("Writing your draft…");
    expect(host.querySelector('[role="alert"]')).toBeNull();
    await overlay({ type: "DraftChunk", text: "Can we move" });
    await overlay({ type: "DraftDone", missing: [] });
    expect(status()).toBe("Draft ready. Press Enter, or click Accept, to put it in.");
    await overlay({ type: "Inserted", via: "typed" });
    await overlay({ type: "Hide" });
    expect(text()).toContain("Put in. That's dictation, in any app with a text box.");
    expect(steps()).toEqual(["done", "done", "optional", "done", "done"]);
  });

  it("after an error, Use my words or accept plain puts the words in: scored as done", async () => {
    await practice();
    await overlay(SHOW);
    await overlay({ type: "Live", done: "can we move", partial: "" });
    await overlay({ type: "Show", placement: "centered", rect: null });
    await overlay({ type: "Error", message: "model_failed" });
    await overlay({ type: "Inserted", via: "pasted" });
    await overlay({ type: "Hide" });
    expect(text()).toContain("Put in. That's dictation, in any app with a text box.");
    expect(text()).not.toContain("Something stopped");
  });

  // t9-vf-105: a comment on the draft rewrites it; the box says so instead of "Draft ready".
  it("a rewrite after a comment says Writing your draft again", async () => {
    await practice();
    await overlay(SHOW);
    await overlay({ type: "DraftDone", missing: [] });
    await overlay({ type: "Commenting", on: true });
    await overlay({ type: "Commenting", on: false });
    await overlay({ type: "DraftChunk", text: "Hello" });
    expect(status()).toBe("Writing your draft…");
  });

  // t9-vf-104: partly typed isn't "couldn't type here".
  it("partly typed: says part went in and how to replace it", async () => {
    await practice();
    await overlay(SHOW);
    await overlay({ type: "DraftDone", missing: [] });
    await overlay({ type: "Inserted", via: "partly_typed" });
    expect(text()).toContain(
      "Only part went in, so the full text is on the clipboard. Select what went in and press Ctrl+V to replace it.",
    );
    expect(text()).not.toContain("couldn't type here");
  });

  // t9-vf-103: how the take ended is announced, from a live region that was there before it.
  it("the result is read out from the live region that shows the steps", async () => {
    await practice();
    const live = host.querySelector('[role="status"]');
    expect(live).not.toBeNull();
    await overlay(SHOW);
    await overlay({ type: "DraftDone", missing: [] });
    await overlay({ type: "Inserted", via: "typed" });
    expect(host.querySelector('[role="status"]')).toBe(live);
    expect(live?.textContent).toContain("Put in.");
    await overlay(SHOW);
    await overlay({ type: "Hide" });
    expect(live?.textContent).toContain("Cancelled. Nothing was typed.");
  });

  // t9-vf-106: the keybind is wired only once the box listens, so a take's first events are seen.
  it("listens for the overlay before it wires the keybind", async () => {
    h.cmds.initializeShortcuts = async () => (
      h.calls.push(`shortcuts(listening=${(h.listeners.get("overlay") ?? []).length > 0})`), ok()
    );
    await practice();
    expect(h.calls).toContain("shortcuts(listening=true)");
    expect(h.calls).not.toContain("shortcuts(listening=false)");
  });

  // t9-vf-109: the mock above registers at once, so a dropped await would pass it. A listen that takes
  // a moment, as the real one does, shows whether the keybind really waits for it.
  it("waits for a slow overlay listener before it wires the keybind (t9-vf-109)", async () => {
    h.slowListen.set("overlay", 40);
    h.cmds.initializeShortcuts = async () => (
      h.calls.push(`shortcuts(listening=${(h.listeners.get("overlay") ?? []).length > 0})`), ok()
    );
    await practice();
    await flush(120);
    expect(h.calls).toContain("shortcuts(listening=true)");
    expect(h.calls).not.toContain("shortcuts(listening=false)");
  });

  // t9-vf-68 (vf-52): the try box shows words, never levels, so it asks the core for no meter and
  // hears neither meter event. (The dictating pill's missing level bars are asserted in the take above.)
  it("starts no mic meter and listens to neither meter event (t9-vf-68)", async () => {
    h.cmds.micLevelStart = async () => (h.calls.push("micLevelStart"), ok());
    await practice();
    await overlay(SHOW);
    expect(h.calls).not.toContain("micLevelStart");
    expect(h.listeners.get("mic-meter") ?? []).toEqual([]);
    expect(h.listeners.get("mic-level") ?? []).toEqual([]);
  });

  it("the finale stays reachable at every point of a take", async () => {
    await practice();
    expect(finish().disabled).toBe(false);
    await overlay(SHOW);
    expect(finish().disabled).toBe(false);
    await overlay({ type: "ContextStart" });
    expect(finish().disabled).toBe(false);
    await overlay({ type: "DraftDone", missing: [] });
    expect(finish().disabled).toBe(false);
    await overlay({ type: "Error", message: "model_failed" });
    expect(finish().disabled).toBe(false);
  });
});

// vc-hunt-M15: while Windows refuses the dictation keybind the core keeps its KeybindUnavailable
// notice active (dictation/keybind.rs). First run reads the active notices and follows notices-changed,
// and never promises a keybind that doesn't work.
describe("When Windows refuses the dictation keybind", () => {
  const taken = { code: "KeybindUnavailable", level: "error", source: "keybind", detail: "ctrl+alt+d is used by another app" };
  const agentTaken = { code: "AgentKeybindUnavailable", level: "error", source: "agentkeybind", detail: "ctrl+alt+a" };
  const keybind = () => <KeybindStep next={() => {}} back={() => {}} />;
  const rowOf = (label: string) => {
    const row = [...host.querySelectorAll(".fr-row")].find((r) => r.querySelector("strong")?.textContent === label);
    if (!row) throw new Error(`no row ${label}`);
    return row;
  };
  // vb-fr-L1: Settings can't be reached until setup ends, so first run says when to change it.
  const AFTER_SETUP = "After setup, choose a different one in Dictation › Keybinds.";
  // VC's condition for M15: it says dictation won't work until the keybind is changed.
  const UNTIL_CHANGED = "dictation won't start until you change it";
  const hasButton = (label: string) => [...host.querySelectorAll("button")].some((b) => b.textContent?.includes(label));

  it("the Keybind step says plainly it isn't working and how to fix it, and promises no try at the end", async () => {
    h.cmds.getActiveNotices = async () => [taken];
    await mount(keybind());
    await flush();
    expect(text()).toContain(AFTER_SETUP);
    expect(host.querySelector('[role="alert"]')?.textContent).toContain(AFTER_SETUP);
    expect(host.querySelector('[role="alert"]')?.textContent).toContain(UNTIL_CHANGED);
    expect(text()).not.toContain(en.firstrun.keybind.tryAtEnd);
    // Not the general notice's words: those send you to Settings now, which setup can't reach.
    expect(text()).not.toContain(en.errors.keybindUnavailable);
  });

  it("with the keybind working, the Keybind step shows no warning", async () => {
    h.cmds.getActiveNotices = async () => [];
    await mount(keybind());
    await flush();
    expect(text()).not.toContain(AFTER_SETUP);
    expect(text()).toContain(en.firstrun.keybind.tryAtEnd);
  });

  it("another keybind's notice isn't the dictation keybind's", async () => {
    h.cmds.getActiveNotices = async () => [agentTaken];
    await mount(keybind());
    await flush();
    expect(text()).not.toContain(AFTER_SETUP);
  });

  it("a refusal raised later shows, and goes once it clears", async () => {
    h.cmds.getActiveNotices = async () => [];
    await mount(keybind());
    await flush();
    expect(text()).not.toContain(AFTER_SETUP);
    emitAll("notices-changed", { notices: [taken], raised: taken });
    await flush();
    expect(text()).toContain(AFTER_SETUP);
    emitAll("notices-changed", { notices: [], raised: null });
    await flush();
    expect(text()).not.toContain(AFTER_SETUP);
  });

  it("All set says so, offers no practice, and warns on Dictation", async () => {
    h.cmds.getActiveNotices = async () => [taken];
    h.cmds.workModeSet = async () => ok();
    h.cmds.modelsInfo = async () => ok({ speech_present: true, writer_present: true });
    useFirstRun.getState().setMicCheck("heard");
    await mount(done());
    await flush();
    expect(text()).toContain(AFTER_SETUP);
    // The lede and the practice both tell you to press the keybind; neither may.
    expect(text()).not.toContain("in any text box to start");
    expect(hasButton(en.firstrun.done.tryButton)).toBe(false);
    expect(host.querySelector("#fr-practice")).toBeNull();
    expect(rowOf("Dictation").querySelector(".fr-tick")?.getAttribute("data-tone")).toBe("warn");
    expect(rowOf("Dictation").textContent).toContain("Ctrl+Alt+D isn't working: another app already uses it.");
  });

  it("with the keybind working, All set still offers the practice", async () => {
    h.cmds.getActiveNotices = async () => [];
    await mount(done());
    await flush();
    expect(text()).not.toContain(AFTER_SETUP);
    expect(hasButton(en.firstrun.done.tryButton)).toBe(true);
  });
});

// t6-23: dictation opens a microphone by its id, so first run saves the id. Names stay what you see.
describe("Microphone step and All set: the microphone is saved by id", () => {
  const usb = { index: "{0.0.1.00000000}.{aaaa}", name: "USB mic", is_default: true };
  const cam = { index: "{0.0.1.00000000}.{cccc}", name: "Webcam mic", is_default: false };
  beforeEach(() => {
    h.cmds.getAvailableMicrophones = async () => ok([usb, cam]);
    h.cmds.micLevelStart = async (device: unknown) => (h.calls.push(`start(${String(device)})`), ok());
    h.cmds.micLevelStop = async () => ok();
  });
  const select = () => host.querySelector("select#fr-mic") as HTMLSelectElement;

  it("picking a microphone saves its id and starts the meter on it", async () => {
    h.cmds.setSelectedMicrophone = async (id: unknown) => (h.calls.push(`set(${String(id)})`), ok());
    await mount(<MicrophoneStep next={() => {}} back={() => {}} />);
    await flush(10);
    expect([...select().options].map((o) => [o.value, o.textContent])).toEqual([
      ["", "Windows default (USB mic)"],
      [usb.index, "USB mic"],
      [cam.index, "Webcam mic"],
    ]);
    await act(async () => {
      select().value = cam.index;
      select().dispatchEvent(new Event("change", { bubbles: true }));
    });
    await flush(10);
    expect(h.calls).toContain(`set(${cam.index})`);
    expect(h.calls[h.calls.length - 1]).toBe(`start(${cam.index})`);
  });

  it("a name saved before t6-23 shows its microphone as picked", async () => {
    h.cmds.getSelectedMicrophone = async () => ok("Webcam mic");
    await mount(<MicrophoneStep next={() => {}} back={() => {}} />);
    await flush(10);
    expect(select().value).toBe(cam.index);
  });

  it("All set names the picked microphone, never its id", async () => {
    h.cmds.getSelectedMicrophone = async () => ok(cam.index);
    h.settings.selected_microphone = cam.index;
    await mount(done());
    await flush(10);
    expect(text()).toContain("Webcam mic");
    expect(text()).not.toContain("{0.0.1");
  });
});

// t6-vf-216: a long device name was cut off in the narrow dropdown with no way to read it.
describe("Microphone step: a long device name can be read", () => {
  const long = "Microphone Array (Intel Smart Sound Technology for Digital Microphones) #2";

  it("the dropdown's tooltip is the chosen microphone's full name", async () => {
    h.cmds.getAvailableMicrophones = async () =>
      ok([
        { index: "0", name: "USB mic", is_default: true },
        { index: "1", name: long, is_default: false },
      ]);
    h.cmds.getSelectedMicrophone = async () => ok("1");
    h.cmds.micLevelStart = async () => ok();
    h.cmds.micLevelStop = async () => ok();
    await mount(<MicrophoneStep next={() => {}} back={() => {}} />);
    await flush(10);
    const select = host.querySelector("#fr-mic") as HTMLSelectElement;
    expect(select.value).toBe("1");
    expect(select.title).toBe(long);
    await act(async () => {
      select.value = "";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await flush(10);
    expect(select.title).toBe("Windows default (USB mic)");
  });

  it("in a narrow window the row stacks, so the dropdown gets the row's full width", () => {
    const css = readFileSync(join(__dirname, "firstrun.css"), "utf8").replace(/\r\n/g, "\n");
    const narrow = /@media \(max-width: 760px\) \{\n([\s\S]*?)\n\}/.exec(css)?.[1] ?? "";
    expect(narrow).toMatch(/\.fr-row:has\(> \.fr-select\) \{[^}]*flex-wrap: wrap/);
    expect(narrow).toMatch(/\.fr-row \.fr-select \{[^}]*width: 100%[^}]*max-width: none/);
  });
});

// vc-hunt-M16: when the button that has focus goes away (it did its job), focus never falls to the page
// body: it moves to the step's heading, or to what comes next, and a live region says what happened.
describe("Focus never falls to the page when a button goes away (vc-hunt-M16)", () => {
  // What the live region says at each spot (the step's en strings).
  const SAID = {
    micAllowed: "Microphone allowed.",
    modelsFound: "All the models are on this PC.",
    workModeOn: "Work mode is on. Try a dictation in the practice box.",
  };
  const announced = () => host.querySelector(".fr-announce")?.textContent ?? "";
  const heading = () => host.querySelector("h1");

  it("mic granted: once Windows allows the microphone, focus is on the step's heading and it says so", async () => {
    let allowed = false;
    h.cmds.getWindowsMicrophonePermissionStatus = async () => ({
      supported: true,
      overall_access: allowed ? "allowed" : "denied",
      desktop_app_access: allowed ? "allowed" : "denied",
      device_access: "allowed",
      app_access: "allowed",
    });
    await mount(<MicrophoneStep next={() => {}} back={() => {}} />);
    await flush();
    const open = button(en.firstrun.mic.openSettings);
    act(() => open.focus());
    expect(document.activeElement).toBe(open);
    allowed = true;
    // The blocked screen reads access again every 2 s.
    await flush(2100);
    await flush();
    expect(text()).toContain(en.firstrun.mic.title);
    expect(document.activeElement).not.toBe(document.body);
    expect(document.activeElement).toBe(heading());
    expect(announced()).toBe(SAID.micAllowed);
  });

  it("Models' Check again: when the models are found, focus is on the step's heading and it says so", async () => {
    let found = false;
    h.cmds.modelsInfo = async () =>
      ok({ speech_present: found, writer_present: true, final_pass_present: true, meeting_speech_present: true });
    await mount(<ModelsStep next={() => {}} back={() => {}} />);
    await flush();
    const again = button(en.firstrun.models.checkAgain);
    act(() => again.focus());
    expect(document.activeElement).toBe(again);
    found = true;
    await act(async () => again.click());
    await flush();
    await flush();
    expect(text()).not.toContain(en.firstrun.models.checkAgain);
    expect(document.activeElement).not.toBe(document.body);
    expect(document.activeElement).toBe(heading());
    expect(announced()).toBe(SAID.modelsFound);
  });

  it("All set's work mode: once it is on, focus is in the practice box and it says so", async () => {
    h.cmds.workModeSet = async () => ok();
    await mount(done());
    const turnOn = button(en.firstrun.done.tryButton);
    act(() => turnOn.focus());
    expect(document.activeElement).toBe(turnOn);
    await act(async () => turnOn.click());
    await flush();
    emitAll("work-mode", { state: "On", cause: "Manual" });
    await flush();
    expect(host.querySelector("#fr-practice")).not.toBeNull();
    expect(document.activeElement).not.toBe(document.body);
    expect(document.activeElement).toBe(host.querySelector("#fr-practice"));
    expect(announced()).toBe(SAID.workModeOn);
  });
});

// vc-hunt-M17: a double-click's second click lands on the next step's primary button (Continue is in the
// same place on every step), so it must not act there. A second, separate click still goes on.
describe("A double-click on Continue moves one step only (vc-hunt-M17)", () => {
  const primary = () => {
    const all = [...host.querySelectorAll(".fr-bar button")];
    const last = all[all.length - 1] as HTMLButtonElement | undefined;
    if (!last) throw new Error(`no primary button in: ${text()}`);
    return last;
  };
  // A real double-click: the first click (detail 1) moves on, the second (detail 2) lands on the
  // primary button of the step that replaced it.
  const doubleClick = async () => {
    await act(async () => void primary().dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 })));
    await act(async () => void primary().dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 2 })));
    await flush();
  };

  it("at Agent, it stops at All set: setup is not finished and the app does not open", async () => {
    useFirstRun.getState().go("agent");
    const onComplete = vi.fn();
    await mount(<FirstRun onComplete={onComplete} />);
    await flush();
    await doubleClick();
    expect(useFirstRun.getState().step).toBe("done");
    expect(text()).toContain(en.firstrun.done.title);
    expect(h.calls).not.toContain("completeOnboarding");
    expect(onComplete).not.toHaveBeenCalled();
  });

  it("at Keybind, it stops at Hey whisper", async () => {
    useFirstRun.getState().go("keybind");
    await mount(<FirstRun onComplete={() => {}} />);
    await flush();
    await doubleClick();
    expect(useFirstRun.getState().step).toBe("hey");
    expect(text()).toContain(en.firstrun.hey.title);
  });

  it("two separate clicks still move two steps", async () => {
    useFirstRun.getState().go("keybind");
    await mount(<FirstRun onComplete={() => {}} />);
    await flush();
    await act(async () => void primary().dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 })));
    await flush();
    await act(async () => void primary().dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 })));
    await flush();
    expect(useFirstRun.getState().step).toBe("workMode");
  });
});

// vc-hunt-L37: All set's work-mode state came only from the store and from events heard while it was
// open. It reads work_mode_get when it opens, so Back, the tray and a relaunch can't leave it wrong.
describe("vc-hunt-L37: All set reads work mode from the core when it opens", () => {
  it("turned on, Back, turned off from the tray, then forward: shows off with the button", async () => {
    useFirstRun.setState({ tryState: "on" });
    h.cmds.workModeGet = async () => ok(false);
    await mount(done());
    await flush();
    expect(useFirstRun.getState().tryState).toBe("off");
    expect(text()).not.toContain("On now");
    expect(host.querySelector("#fr-practice")).toBeNull();
    expect(button("Turn on work mode and try it")).toBeTruthy();
  });

  it("reopened while work mode is on: shows on, with the try box", async () => {
    h.cmds.workModeGet = async () => ok(true);
    await mount(done());
    await flush();
    expect(useFirstRun.getState().tryState).toBe("on");
    expect(text()).toContain("On now");
    expect(host.querySelector("#fr-practice")).not.toBeNull();
  });

  it("no work_mode_get in this build, or an error: what it showed stays", async () => {
    useFirstRun.setState({ tryState: "on" });
    await mount(done());
    await flush();
    expect(useFirstRun.getState().tryState).toBe("on");
    await act(async () => root!.unmount());
    root = null;
    h.cmds.workModeGet = async () => ({ status: "error", error: "busy" });
    useFirstRun.setState({ tryState: "off" });
    await mount(done());
    await flush();
    expect(useFirstRun.getState().tryState).toBe("off");
  });

  it("a start clicked before the answer comes isn't undone by it", async () => {
    h.cmds.workModeGet = async () => (await new Promise((r) => setTimeout(r, 30)), ok(false));
    h.cmds.workModeSet = async () => ok();
    await mount(done());
    await act(async () => button("Turn on work mode and try it").click());
    await flush();
    emitAll("work-mode", { state: "Loading", cause: "Manual" });
    await flush(50);
    expect(useFirstRun.getState().tryState).toBe("loading");
    emitAll("work-mode", { state: "On", cause: "Manual" });
    await flush();
    expect(useFirstRun.getState().tryState).toBe("on");
  });

  it("turned on from the tray while All set is open: shows on; an older read doesn't undo it", async () => {
    h.cmds.workModeGet = async () => (await new Promise((r) => setTimeout(r, 30)), ok(false));
    await mount(done());
    await flush();
    emitAll("work-mode", { state: "On", cause: "Manual" });
    await flush(50);
    expect(useFirstRun.getState().tryState).toBe("on");
    expect(text()).toContain("On now");
  });
});

// vc-hunt-L7 (t9-vf-83): work_mode_get counts Loading as on, so All set could say "On now" while the
// models were still loading. It reads work_mode_state, which says which of the three it is.
describe("vc-hunt-L7: All set doesn't call work mode on while the models still load", () => {
  const loading = () => expect(button("Loading the models")).toBeTruthy();

  it("opened while the models load: no On now and no try box until the core says On", async () => {
    h.cmds.workModeGet = async () => ok(true);
    h.cmds.workModeState = async () => ok("Loading");
    await mount(done());
    await flush();
    expect(useFirstRun.getState().tryState).toBe("loading");
    expect(text()).not.toContain("On now");
    expect(host.querySelector("#fr-practice")).toBeNull();
    loading();
    emitAll("work-mode", { state: "On", cause: "Manual" });
    await flush();
    expect(useFirstRun.getState().tryState).toBe("on");
    expect(host.querySelector("#fr-practice")).not.toBeNull();
  });

  it("turned on from the tray while All set is open: loading, then off with the reason if it fails", async () => {
    h.cmds.workModeState = async () => ok("Off");
    await mount(done());
    await flush();
    emitAll("work-mode", { state: "Loading", cause: "Manual" });
    await flush();
    expect(useFirstRun.getState().tryState).toBe("loading");
    loading();
    emitAll("work-mode", { state: "Off", cause: "Manual", error: "the writing model is missing" });
    await flush();
    expect(useFirstRun.getState().tryState).toBe("failed");
    expect(text()).toContain("Couldn't turn on work mode: the writing model is missing.");
  });

  it("a click with no change while it still loads waits for On", async () => {
    const seen: string[] = [];
    let emit: (s: "Off" | "Loading" | "On") => void = () => {};
    const result = tryWorkMode({
      source: { workModeSet: async () => ok(), workModeGet: async () => ok(true), workModeState: async () => ok("Loading") },
      subscribe: async (fn) => ((emit = fn), () => {}),
      onLoading: () => seen.push("loading"),
      quietMs: 1,
    });
    await flush(20);
    expect(seen).toEqual(["loading"]);
    emit("On");
    expect(await result).toBe("on");
  });
});

// t9-vf-60b: the Work mode and Agent rows' ticks, as All set draws them.
describe("All set's Work mode and Agent ticks", () => {
  /** The summary row's tick: its tone, or "tick" for the plain check. */
  const tickOf = (title: string) => {
    const rows = [...host.querySelectorAll('[aria-label="Your setup"] .fr-row')];
    const row = rows.find((r) => r.querySelector("strong")?.textContent === title);
    const mark = row?.querySelector(".fr-tick");
    if (!mark) throw new Error(`no row "${title}" in: ${text()}`);
    return mark.getAttribute("data-tone") ?? "tick";
  };
  const open = async () => {
    await mount(done());
    await flush(10);
  };

  it("work mode off is a dash; on is a tick", async () => {
    h.cmds.workModeState = async () => ok("Off");
    await open();
    expect(tickOf("Work mode")).toBe("idle");
    emitAll("work-mode", { state: "On", cause: "Manual" });
    await flush();
    expect(tickOf("Work mode")).toBe("tick");
  });

  it("an agent key that is found is a tick", async () => {
    h.cmds.agentKeyPresent = async () => ok(true);
    await open();
    expect(tickOf("Agent")).toBe("tick");
  });

  it("no agent key is a dash", async () => {
    h.cmds.agentKeyPresent = async () => ok(false);
    await open();
    expect(tickOf("Agent")).toBe("idle");
  });

  it("a skipped agent is a dash, key or not", async () => {
    h.cmds.agentKeyPresent = async () => ok(true);
    useFirstRun.setState({ agentSkipped: true });
    await open();
    expect(tickOf("Agent")).toBe("idle");
  });
});
