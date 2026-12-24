import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@/bindings", () => ({ commands: {}, events: {} }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));
vi.mock("@/hooks/useSettings", () => ({ useSettings: () => ({ getSetting: () => undefined, updateSetting: vi.fn() }) }));

import {
  callOptional,
  checkAgentKey,
  checkModels,
  optionalCommand,
  readModelsInfo,
  unwrap,
} from "./optionalCommands";
import { saveWorkModeChoices } from "./FirstRun";
import { MIC_METER_EVENT, foldLevels, micAccessFrom, resetMeterQueue, startMeter } from "./useFirstRunBackend";

const ok = (data: unknown) => async () => ({ status: "ok", data });
const fail = async () => ({ status: "error", error: "nope" });

describe("optionalCommand", () => {
  it("finds only real, own functions", () => {
    const src = { modelsInfo: async () => [], notAFunction: 3 };
    expect(optionalCommand("modelsInfo", src)).toBeTypeOf("function");
    expect(optionalCommand("notAFunction", src)).toBeNull();
    expect(optionalCommand("missing", src)).toBeNull();
    expect(optionalCommand("toString", src)).toBeNull();
  });
  it("a throwing or failing command reads as not ok, a missing one as null", async () => {
    const src = {
      boom: async () => {
        throw new Error("x");
      },
      fails: fail,
      bare: async () => true,
    };
    expect(await callOptional("boom", [], src)).toEqual({ ok: false });
    expect(await callOptional("fails", [], src)).toEqual({ ok: false });
    expect(await callOptional("bare", [], src)).toEqual({ ok: true, data: true });
    expect(await callOptional("missing", [], src)).toBeNull();
  });
  it("unwraps binding results", () => {
    expect(unwrap({ status: "ok", data: 5 })).toEqual({ ok: true, data: 5 });
    expect(unwrap({ status: "error", error: "e" })).toEqual({ ok: false });
  });
});

// t9-vf-10 / t9-vf-20: presence comes only from models_info's own flags; nothing is assumed or guessed.
describe("models (models_info)", () => {
  const unknown = { speech: "unknown", writer: "unknown", finalPass: "unknown", meetingSpeech: "unknown" };
  it("reads speech_present and writer_present", () => {
    expect(readModelsInfo({ speech_present: true, writer_present: false, speech_loaded: false })).toEqual({ ...unknown, speech: "present", writer: "missing" });
  });
  it("a flag that isn't a boolean, or a missing flag, is unknown, never the other model's answer", () => {
    expect(readModelsInfo({ speech_present: true })).toEqual({ ...unknown, speech: "present" });
    expect(readModelsInfo({ speech_present: "yes", writer_present: 1, final_pass_present: "no", meeting_speech_present: 0 })).toEqual(unknown);
    expect(readModelsInfo([{ role: "speech-to-text", present: true }])).toEqual(unknown);
    expect(readModelsInfo(null)).toEqual(unknown);
    expect(readModelsInfo(JSON.parse('{"__proto__": {"writer_present": true, "meeting_speech_present": true}}'))).toEqual(unknown);
  });
  // d165: the accuracy model (the final pass's Parakeet) and meeting transcription's model, each from its own flag.
  it("reads final_pass_present and meeting_speech_present; a final pass that's off needs no model (d165)", () => {
    const both = { speech_present: true, writer_present: true };
    expect(readModelsInfo({ ...both, final_pass_present: false, meeting_speech_present: true })).toEqual({
      speech: "present",
      writer: "present",
      finalPass: "missing",
      meetingSpeech: "present",
    });
    expect(readModelsInfo({ ...both, final_pass_present: true, meeting_speech_present: false })).toMatchObject({ finalPass: "present", meetingSpeech: "missing" });
    expect(readModelsInfo({ ...both, final_pass_present: null, meeting_speech_present: true })).toMatchObject({ finalPass: "off" });
    // A core without the d165 flags: not checked, never present.
    expect(readModelsInfo(both)).toMatchObject({ finalPass: "unknown", meetingSpeech: "unknown" });
  });
  // vc-fr-d165-L1: pass settings that couldn't be read are "couldn't check", never "off" (which hides the row).
  it("a final pass whose settings couldn't be read is unknown, not off", () => {
    const both = { speech_present: true, writer_present: true, meeting_speech_present: true };
    expect(readModelsInfo({ ...both, final_pass_present: null, final_pass_error: "no such table: settings" })).toMatchObject({ finalPass: "unknown" });
    expect(readModelsInfo({ ...both, final_pass_present: null, final_pass_error: null })).toMatchObject({ finalPass: "off" });
  });
  it("without the command, or when it fails, all are unknown", async () => {
    expect(await checkModels({})).toEqual(unknown);
    expect(await checkModels({ modelsInfo: fail })).toEqual(unknown);
    expect(
      await checkModels({ modelsInfo: ok({ speech_present: true, writer_present: true, final_pass_present: true, meeting_speech_present: true }) }),
    ).toEqual({ speech: "present", writer: "present", finalPass: "present", meetingSpeech: "present" });
  });
});

describe("agent key (agent_key_present)", () => {
  it("found or missing only from a boolean answer", async () => {
    expect(await checkAgentKey({ agentKeyPresent: ok(true) })).toBe("found");
    expect(await checkAgentKey({ agentKeyPresent: ok(false) })).toBe("missing");
    expect(await checkAgentKey({ agentKeyPresent: ok("sk-…") })).toBe("unknown");
    expect(await checkAgentKey({ agentKeyPresent: fail })).toBe("unknown");
    expect(await checkAgentKey({})).toBe("unknown");
  });
});

describe("micAccessFrom (Windows microphone privacy)", () => {
  const s = (overall: string, desktop: string, supported = true) => ({ supported, overall_access: overall, desktop_app_access: desktop });
  it("denied anywhere is blocked", () => {
    expect(micAccessFrom(s("denied", "allowed"))).toBe("blocked");
    expect(micAccessFrom(s("allowed", "denied"))).toBe("blocked");
  });
  it("only an explicit allow is allowed; anything else is unknown", () => {
    expect(micAccessFrom(s("allowed", "allowed"))).toBe("allowed");
    expect(micAccessFrom(s("unknown", "unknown"))).toBe("unknown");
    expect(micAccessFrom(s("allowed", "allowed", false))).toBe("unknown");
  });
});

describe("saveWorkModeChoices", () => {
  const store = new Map<string, string>();
  beforeEach(() => {
    store.clear();
    vi.stubGlobal("localStorage", {
      setItem: (k: string, v: string) => store.set(k, v),
      getItem: (k: string) => store.get(k) ?? null,
      removeItem: (k: string) => store.delete(k),
    });
  });
  afterEach(() => vi.unstubAllGlobals());

  it("sends the idle choice as the core stores it, never turns work mode on, and leaves localStorage alone", async () => {
    const calls: unknown[][] = [];
    const src = {
      workModeIdleSet: async (...a: unknown[]) => (calls.push(["idle", ...a]), { status: "ok", data: null }),
      workModeSet: async (...a: unknown[]) => (calls.push(["on", ...a]), { status: "ok", data: null }),
    };
    expect(await saveWorkModeChoices("60", src)).toEqual({ idleSaved: true });
    expect(await saveWorkModeChoices("never", src)).toEqual({ idleSaved: true });
    expect(calls).toEqual([["idle", "60"], ["idle", "never"]]);
    expect(store.size).toBe(0);
  });
  it("says so without the command, or when it fails, and stashes nothing nobody reads (vc-hunt-L6)", async () => {
    expect(await saveWorkModeChoices("never", {})).toEqual({ idleSaved: false });
    expect(await saveWorkModeChoices("15", { workModeIdleSet: fail })).toEqual({ idleSaved: false });
    expect(store.size).toBe(0);
  });
});

describe("foldLevels (the mic meter)", () => {
  const flat = Array.from({ length: 16 }, () => 0);
  it("the core's RMS number slides in on the right", () => {
    const next = foldLevels(flat, 0.5);
    expect(next).toHaveLength(16);
    expect(next[15]).toBe(0.5);
  });
  it("a set of bars replaces the meter, padded to 16", () => {
    const next = foldLevels(flat, [0.2, 0.4]);
    expect(next).toHaveLength(16);
    expect(next.slice(-2)).toEqual([0.2, 0.4]);
  });
  it("an object with a level works too; junk is clamped or ignored", () => {
    expect(foldLevels(flat, { level: 2 })[15]).toBe(1);
    expect(foldLevels(flat, [Number.NaN, -1])[15]).toBe(0);
    expect(foldLevels(flat, "loud")).toBe(flat);
  });
});

describe("the mic meter's start and stop", () => {
  beforeEach(() => resetMeterQueue());
  it("listens to mic-meter, never the overlay's mic-level (t9-vf-32)", () => {
    expect(MIC_METER_EVENT).toBe("mic-meter");
  });
  it("stop waits for an in-flight start, so the mic can't be left open (t9-vf-31)", async () => {
    const order: string[] = [];
    let finishStart: (v: unknown) => void = () => {};
    const call = (name: string, args?: unknown[]) => {
      order.push(`${name}(${JSON.stringify(args ?? [])})`);
      return name === "micLevelStart"
        ? new Promise((r) => (finishStart = (v) => (order.push("start settled"), r(v))))
        : Promise.resolve({ ok: true, data: null });
    };
    const meter = startMeter("USB mic", call);
    const stopped = meter.stop();
    await Promise.resolve();
    expect(order).toEqual(['micLevelStart(["USB mic"])']);
    finishStart({ ok: true, data: null });
    await stopped;
    expect(order).toEqual(['micLevelStart(["USB mic"])', "start settled", "micLevelStop([])"]);
  });
  it("a failed start is still followed by a stop", async () => {
    const names: string[] = [];
    const call = (name: string) => (names.push(name), name === "micLevelStart" ? Promise.reject(new Error("busy")) : Promise.resolve(null));
    await startMeter(null, call).stop();
    expect(names).toEqual(["micLevelStart", "micLevelStop"]);
  });
});


// t9-vf-50: the core's stop has no token, so a new start must wait for the old stop.
describe("meter restarts are serialised", () => {
  beforeEach(() => resetMeterQueue());
  it("a second start is sent only after the first meter's stop has gone through", async () => {
    const order: string[] = [];
    const call = (name: string, args?: unknown[]) => (order.push(`${name}${args?.length ? `(${String(args[0])})` : ""}`), Promise.resolve({ ok: true, data: null }));
    const first = startMeter(null, call);
    await first.started;
    const second = startMeter("USB mic", call);
    // The second start waits; nothing is sent until the first stops.
    await Promise.resolve();
    expect(order).toEqual(["micLevelStart(null)"]);
    await first.stop();
    await second.started;
    expect(order).toEqual(["micLevelStart(null)", "micLevelStop", "micLevelStart(USB mic)"]);
    await second.stop();
    expect(order[order.length - 1]).toBe("micLevelStop");
  });
  it("stop is idempotent: calling it twice sends one stop", async () => {
    const names: string[] = [];
    const call = (name: string) => (names.push(name), Promise.resolve(null));
    const m = startMeter(null, call);
    await Promise.all([m.stop(), m.stop()]);
    expect(names).toEqual(["micLevelStart", "micLevelStop"]);
  });
});

// t9-vf-64: a start the core never answers can't hold the queue (or the mic) forever.
describe("a start that never settles", () => {
  beforeEach(() => resetMeterQueue());
  it("times out as failed, still sends its stop, and lets the next start through", async () => {
    const names: string[] = [];
    const call = (name: string) => (names.push(name), name === "micLevelStart" && names.length === 1 ? new Promise(() => {}) : Promise.resolve({ ok: true }));
    const stuck = startMeter(null, call, 10);
    expect(await stuck.started).toEqual({ ok: false });
    const next = startMeter("USB mic", call, 10);
    await stuck.stop();
    expect(await next.started).toEqual({ ok: true });
    expect(names).toEqual(["micLevelStart", "micLevelStop", "micLevelStart"]);
  });
});

// t9-vf-80: a start that answers after its timeout opened the mic after the stop had gone out; it is stopped again.
describe("a start that answers after its timeout", () => {
  beforeEach(() => resetMeterQueue());
  /** A core whose first micLevelStart answers only when told to; every other call answers at once. */
  const slowCore = () => {
    const names: string[] = [];
    let answer: (v: unknown) => void = () => {};
    const call = (name: string) => {
      names.push(name);
      return name === "micLevelStart" && names.length === 1 ? new Promise((r) => (answer = r)) : Promise.resolve({ ok: true });
    };
    return { names, call, answer: (v: unknown) => answer(v) };
  };
  const tick = () => new Promise((r) => setTimeout(r, 0));
  it("is stopped when it finally opens the mic", async () => {
    const core = slowCore();
    const m = startMeter(null, core.call, 10);
    expect(await m.started).toEqual({ ok: false });
    await m.stop();
    core.answer({ ok: true });
    await tick();
    expect(core.names).toEqual(["micLevelStart", "micLevelStop", "micLevelStop"]);
  });
  it("is not stopped over a newer meter that has started since", async () => {
    const core = slowCore();
    const m = startMeter(null, core.call, 10);
    await m.started;
    const next = startMeter("USB mic", core.call, 10);
    await m.stop();
    await next.started;
    core.answer({ ok: true });
    await tick();
    expect(core.names).toEqual(["micLevelStart", "micLevelStop", "micLevelStart"]);
    await next.stop();
  });
  it("leaves no timer behind once the start has answered", async () => {
    vi.useFakeTimers();
    try {
      const m = startMeter(null, async () => ({ ok: true }), 5000);
      await m.started;
      expect(vi.getTimerCount()).toBe(0);
    } finally {
      vi.useRealTimers();
    }
  });
});
