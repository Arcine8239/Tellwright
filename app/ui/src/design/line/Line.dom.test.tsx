// @vitest-environment happy-dom
// The line (overhaul 1-DIRECTION.md): one component, every state. It moves only while something is
// live and visible, stays still under reduced motion and high contrast, and always has its state in words.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Line, type LineProps, type LineState } from "./Line";
import { Mark } from "./Mark";
import { W, along } from "./shape";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let host: HTMLDivElement;
let frames: Map<number, FrameRequestCallback>;
let nextId: number;
let requested: number;
let media: Record<string, boolean>;
let visibility: DocumentVisibilityState;

beforeEach(() => {
  frames = new Map();
  nextId = 0;
  requested = 0;
  media = {};
  visibility = "visible";
  vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
    requested++;
    frames.set(++nextId, cb);
    return nextId;
  });
  vi.stubGlobal("cancelAnimationFrame", (id: number) => void frames.delete(id));
  vi.spyOn(window, "matchMedia").mockImplementation(
    (q: string) =>
      ({ matches: !!media[q], media: q, addEventListener() {}, removeEventListener() {} }) as unknown as MediaQueryList,
  );
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => visibility });
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const show = (el: ReactElement) => act(() => root.render(el));
const line = (p: Partial<LineProps> & { state: LineState }) => <Line label="Listening" {...p} />;
const paths = () => [...host.querySelectorAll<SVGPathElement>("path[data-part]")];
const part = (name: string) => paths().filter((p) => p.getAttribute("data-part") === name);
/** Every y a path visits (M x y and L x y pairs; H keeps the y). */
const ys = (p: SVGPathElement) =>
  [...(p.getAttribute("d") ?? "").matchAll(/[ML]\s*[-\d.]+[ ,]([-\d.]+)/g)].map((m) => Number(m[1]));
const flat = (p: SVGPathElement) => new Set(ys(p)).size <= 1;
/** Run the frames that are waiting, once. */
const tick = (ms: number) =>
  act(() => {
    const waiting = [...frames.values()];
    frames.clear();
    for (const cb of waiting) cb(ms);
  });
const REDUCED = "(prefers-reduced-motion: reduce)";
const FORCED = "(forced-colors: active)";
const STATES: LineState[] = ["idle", "listening", "context", "thinking", "writing", "done", "paused", "error", "progress", "timer", "empty"];

describe("the line says its state", () => {
  it.each(STATES)("%s is named by its label", (state) => {
    show(line({ state, label: "What is happening" }));
    const el = host.querySelector(".w-line")!;
    expect(el.getAttribute("data-state")).toBe(state);
    expect(el.getAttribute("aria-label")).toBe("What is happening");
    expect(el.getAttribute("role")).toBe(state === "progress" ? "progressbar" : "img");
  });

  it("with an empty label it is decoration beside the words, hidden from screen readers", () => {
    show(line({ state: "idle", label: "" }));
    const el = host.querySelector(".w-line")!;
    expect(el.getAttribute("aria-hidden")).toBe("true");
    expect(el.getAttribute("role")).toBeNull();
  });
});

describe("still when idle", () => {
  it.each(["idle", "done", "paused", "error", "progress", "timer", "empty"] as LineState[])(
    "%s asks for no animation frame",
    (state) => {
      show(line({ state, level: 0.5 }));
      expect(requested).toBe(0);
    },
  );

  it("idle is one flat hairline", () => {
    show(line({ state: "idle" }));
    expect(paths()).toHaveLength(1);
    expect(flat(paths()[0]!)).toBe(true);
  });

  it.each(["listening", "context", "thinking"] as LineState[])("%s moves while visible", (state) => {
    show(line({ state, level: 0.8 }));
    expect(frames.size).toBe(1);
    const before = part("wave")[0]!.getAttribute("d");
    tick(0);
    tick(400);
    expect(part("wave")[0]!.getAttribute("d")).not.toBe(before);
    expect(frames.size).toBe(1);
  });

  it.each([REDUCED, FORCED])("under %s the shape is drawn and nothing moves", (query) => {
    media[query] = true;
    show(line({ state: "listening", level: 0.8 }));
    expect(flat(part("wave")[0]!)).toBe(false);
    expect(requested).toBe(0);
  });

  it("asks for nothing while the window is hidden, starts when shown, stops when hidden again", () => {
    visibility = "hidden";
    show(line({ state: "listening", level: 0.8 }));
    expect(requested).toBe(0);
    visibility = "visible";
    act(() => void document.dispatchEvent(new Event("visibilitychange")));
    expect(frames.size).toBe(1);
    visibility = "hidden";
    act(() => void document.dispatchEvent(new Event("visibilitychange")));
    expect(frames.size).toBe(0);
  });

  it("cancels its frame when it goes idle, and when it leaves the page", () => {
    show(line({ state: "listening", level: 0.8 }));
    show(line({ state: "idle" }));
    expect(frames.size).toBe(0);
    show(line({ state: "thinking" }));
    expect(frames.size).toBe(1);
    act(() => root.render(<></>));
    expect(frames.size).toBe(0);
  });
});

describe("shapes", () => {
  it("listening at level 0 lies flat (the real level, not a fake one)", () => {
    media[REDUCED] = true;
    show(line({ state: "listening", level: 0 }));
    expect(flat(part("wave")[0]!)).toBe(true);
  });

  it("listening with recent levels follows them along the line", () => {
    media[REDUCED] = true;
    show(line({ state: "listening", values: [0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1], height: 40 }));
    const y = ys(part("wave")[0]!);
    const swing = (a: number[]) => Math.max(...a.map((v) => Math.abs(v - 20)));
    expect(swing(y.slice(0, Math.floor(y.length / 3)))).toBeLessThan(0.5);
    expect(swing(y.slice(Math.ceil(y.length / 2)))).toBeGreaterThan(3);
  });

  it("listening at 0.7 is 6 to 9 clean cycles, swinging 80% of the height, flat at both ends", () => {
    media[REDUCED] = true;
    show(line({ state: "listening", level: 0.7, height: 40 }));
    const off = ys(part("wave")[0]!).map((y) => y - 20);
    const peak = Math.max(...off.map(Math.abs));
    expect(peak).toBeGreaterThan(14.5);
    expect(peak).toBeLessThanOrEqual(16.1);
    const signs = off.filter((v) => Math.abs(v) > 0.05).map(Math.sign);
    const crossings = signs.filter((s, i) => i > 0 && s !== signs[i - 1]).length;
    expect(crossings).toBeGreaterThanOrEqual(11);
    expect(crossings).toBeLessThanOrEqual(18);
    expect([off[0], off[off.length - 1]]).toEqual([0, 0]);
  });

  it.each([
    ["jumping every sample", Array.from({ length: 40 }, (_, i) => (i % 2 ? 0.95 : 0.15))],
    ["a few samples", [0.2, 1, 0.1, 0.9, 0.3, 0.8]],
    ["speech", Array.from({ length: 32 }, (_, i) => 0.5 + 0.45 * Math.sin(i * 2.3) * Math.sin(i * 0.7))],
  ])("levels shape the envelope, never the wave: one turn in each half cycle (%s)", (_, values) => {
    media[REDUCED] = true;
    show(line({ state: "listening", values, height: 40 }));
    const off = ys(part("wave")[0]!).map((y) => y - 20);
    let turns = 0;
    let way = 0;
    for (let i = 1; i < off.length; i++) {
      const step = Math.sign(off[i]! - off[i - 1]!);
      if (step === 0) continue;
      if (way !== 0 && step !== way && Math.abs(off[i - 1]!) > 0.4) turns++;
      way = step;
    }
    expect(turns).toBeLessThanOrEqual(14);
  });

  it("the envelope still follows the levels from quiet to loud", () => {
    expect(along([0, 1], W * 0.1)).toBeLessThan(along([0, 1], W * 0.5));
    expect(along([0, 1], W * 0.5)).toBeCloseTo(0.5, 5);
    expect(along([0, 1], W * 0.9)).toBeGreaterThan(along([0, 1], W * 0.5));
    const loudEnd = Array.from({ length: 30 }, (_, i) => (i < 15 ? 0.1 : 0.9));
    expect(along(loudEnd, W * 0.2)).toBeLessThan(0.2);
    expect(along(loudEnd, W * 0.8)).toBeGreaterThan(0.8);
  });

  it("context splits into two strands", () => {
    show(line({ state: "context", level: 0.5 }));
    expect(part("wave")).toHaveLength(1);
    expect(part("strand")).toHaveLength(1);
    expect(part("wave")[0]!.getAttribute("d")).not.toBe(part("strand")[0]!.getAttribute("d"));
  });

  it("writing lies down from the left and ends flat, then asks for no more frames", () => {
    show(line({ state: "writing" }));
    expect(flat(part("wave")[0]!)).toBe(false);
    tick(0);
    tick(1000);
    expect(flat(part("wave")[0]!)).toBe(true);
    expect(frames.size).toBe(0);
  });

  it("writing is flat at once under reduced motion", () => {
    media[REDUCED] = true;
    show(line({ state: "writing" }));
    expect(flat(part("wave")[0]!)).toBe(true);
  });

  it("error is a gap with two end ticks", () => {
    show(line({ state: "error" }));
    const d = part("base")[0]!.getAttribute("d")!;
    expect(d.match(/M/g)).toHaveLength(4);
  });

  it("progress fills from the left to the fraction done, and says the number", () => {
    show(line({ state: "progress", level: 0.4, label: "Loading model" }));
    expect(part("fill")[0]!.getAttribute("d")).toMatch(/^M 0 [\d.]+ H 120$/);
    expect(host.querySelector(".w-line")!.getAttribute("aria-valuenow")).toBe("40");
  });

  it("progress stays between 0 and 100", () => {
    show(line({ state: "progress", level: 7 }));
    expect(host.querySelector(".w-line")!.getAttribute("aria-valuenow")).toBe("100");
    expect(part("fill")[0]!.getAttribute("d")).toMatch(/H 300$/);
  });

  it("a timer's line shortens as the time runs out", () => {
    show(line({ state: "timer", level: 0.25 }));
    expect(part("fill")[0]!.getAttribute("d")).toMatch(/H 75$/);
  });

  const meeting = {
    state: "idle" as const,
    height: 30,
    spans: [
      { from: 0.1, to: 0.4, voice: "cobalt" as const },
      { from: 0.6, to: 0.9, voice: "lilac" as const },
    ],
    ticks: [0.25],
  };

  it("each voice stretch of a meeting is its own small still wave in its voice", () => {
    show(line(meeting));
    const spans = part("span");
    expect(spans.map((s) => s.getAttribute("style"))).toEqual(["stroke: var(--w-cobalt);", "stroke: var(--w-lilac);"]);
    expect(spans[0]!.getAttribute("d")).toMatch(/^M 30 15 L .* L 119 15$/);
    expect(spans[1]!.getAttribute("d")).toMatch(/^M 180 15 L .* L 269 15$/);
    for (const s of spans) expect(flat(s)).toBe(false);
    const heights = spans.map((s) => Math.max(...ys(s).map((y) => Math.abs(y - 15))));
    expect(Math.abs(heights[0]! - heights[1]!)).toBeGreaterThan(0.5);
    expect(requested).toBe(0);
  });

  it("even a very short turn in a long meeting stands up from the line", () => {
    show(line({ ...meeting, height: 28, spans: [{ from: 0.5, to: 0.504, voice: "cobalt" as const }] }));
    const off = ys(part("span")[0]!).map((y) => Math.abs(y - 14));
    expect(Math.max(...off)).toBeGreaterThan(2);
  });

  it("the waves are the same every time they are drawn", () => {
    show(line(meeting));
    const first = part("span").map((s) => s.getAttribute("d"));
    act(() => root.render(<></>));
    show(line({ ...meeting, spans: meeting.spans.map((s) => ({ ...s })) }));
    expect(part("span").map((s) => s.getAttribute("d"))).toEqual(first);
  });

  it("silence is a flat hairline between the voices, and a flag is a tick the full height", () => {
    show(line(meeting));
    expect(part("base")[0]!.getAttribute("d")).toBe("M 0 15 H 30 M 119 15 H 180 M 269 15 H 300");
    expect(part("tick")[0]!.getAttribute("d")).toBe("M 75 1 V 29");
  });

  it("a progress that is only a measure is ink, not the live colour", () => {
    show(line({ state: "progress", level: 0.5 }));
    expect(host.querySelector(".w-line")!.getAttribute("data-live")).toBeNull();
    show(line({ state: "progress", level: 0.5, live: false }));
    expect(host.querySelector(".w-line")!.getAttribute("data-live")).toBe("false");
    const css = readFileSync(resolve(__dirname, "line.css"), "utf8");
    expect(css).toMatch(/\.w-line\[data-live="false"\] \[data-part="fill"\][^{]*\{\s*stroke: var\(--w-ink\)/);
  });
});

describe("line.css", () => {
  const css = readFileSync(resolve(__dirname, "line.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");

  it("flare is only on live states", () => {
    const users = [...css.matchAll(/([^{}]+)\{[^{}]*var\(--w-(flare|live)\)[^{}]*\}/g)].flatMap((m) =>
      m[1]!.split(",").map((s) => s.trim()),
    );
    expect(users.length).toBeGreaterThan(0);
    for (const sel of users) expect(sel).toMatch(/data-state="(listening|context|progress|timer)"/);
  });

  it("is drawn in a system colour under Windows High Contrast", () => {
    expect(css).toMatch(/@media \(forced-colors: active\)\s*\{[\s\S]*stroke:\s*CanvasText/);
  });

  it("has no raw colour of its own", () => {
    expect(css).not.toMatch(/#[0-9a-f]{3,8}\b|oklch\(|rgba?\(|hsl\(/i);
  });
});

describe("the mark", () => {
  it("is one stroke, decoration by default, named when it stands alone", () => {
    show(<Mark />);
    const svg = host.querySelector("svg")!;
    expect(svg.querySelectorAll("path")).toHaveLength(1);
    expect(svg.getAttribute("aria-hidden")).toBe("true");
    show(<Mark title="Whisper" />);
    const named = host.querySelector("svg")!;
    expect(named.getAttribute("role")).toBe("img");
    expect(named.getAttribute("aria-label")).toBe("Whisper");
  });
});
