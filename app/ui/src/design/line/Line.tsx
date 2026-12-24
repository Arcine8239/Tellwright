// The line (overhaul "One line"): Whisper's one ornament. Every surface imports this, nobody redraws it.
// It asks for animation frames only while a live state is on a visible page, and draws the same shapes
// without movement under reduced motion and Windows High Contrast. The state is always said in words
// too: `label` names it, or is "" when the words already stand beside it.
import { useEffect, useMemo, useRef, useState } from "react";
import type { Hue } from "../tokens";
import { cx } from "../primitives/cx";
import { W, broken, bump, clamp01, flatLine, packet, packetAt, silence, strand, stretch, voice } from "./shape";
import "./line.css";

export type LineState =
  | "idle"
  | "rest"
  | "listening"
  | "context"
  | "thinking"
  | "writing"
  | "done"
  | "paused"
  | "error"
  | "progress"
  | "timer"
  | "empty";

/** One voice's stretch of a meeting, as fractions of its length. */
export interface LineSpan {
  from: number;
  to: number;
  voice: Hue;
}

export interface LineProps {
  state: LineState;
  /** listening, context: the real mic level, 0 to 1. progress: the part done. timer: the part left. */
  level?: number;
  /** listening: recent mic levels, oldest first, spread along the line. */
  values?: readonly number[];
  /** The meeting timeline: a colour per voice, over the flat line. */
  spans?: readonly LineSpan[];
  /** Flags on the timeline, as fractions of its length. */
  ticks?: readonly number[];
  /** progress: false for a measure that is not a job running now (ink, not the live colour). */
  live?: boolean;
  /** In pixels. */
  height?: number;
  /** The state in words (the accessible name); "" when the words are already beside the line. */
  label: string;
  className?: string;
}

const STILL = ["(prefers-reduced-motion: reduce)", "(forced-colors: active)"];
const isStill = () => typeof window !== "undefined" && STILL.some((q) => window.matchMedia?.(q).matches);

function useStill() {
  const [still, setStill] = useState(isStill);
  useEffect(() => {
    const lists = STILL.map((q) => window.matchMedia?.(q)).filter(Boolean);
    const update = () => setStill(isStill());
    lists.forEach((l) => l!.addEventListener("change", update));
    return () => lists.forEach((l) => l!.removeEventListener("change", update));
  }, []);
  return still;
}

const MOVING: readonly LineState[] = ["listening", "context", "thinking", "writing"];
/** The moment a still picture is taken at. */
const T_STILL = 1;
const WRITE_MS = 320;

export function Line({ state, level, values, spans, ticks, live: isLive, height = 24, label, className }: LineProps) {
  const still = useStill();
  const moving = !still && MOVING.includes(state);
  const wave = useRef<SVGPathElement>(null);
  const other = useRef<SVGPathElement>(null);
  const live = useRef({ level: 0, values });
  live.current = { level: clamp01(level ?? (state === "writing" ? 0.6 : 0)), values };

  useEffect(() => {
    if (!moving) return;
    let frame = 0;
    let start: number | null = null;
    let shown = live.current.level;
    const draw = (ms: number) => {
      start ??= ms;
      const t = T_STILL + ms / 1000;
      shown += (live.current.level - shown) * 0.25;
      const at = { height, t, level: shown, values: live.current.values };
      if (state === "listening") wave.current?.setAttribute("d", voice(at));
      else if (state === "thinking") wave.current?.setAttribute("d", packet(height, packetAt(t)));
      else if (state === "context") {
        wave.current?.setAttribute("d", strand(at, 1));
        other.current?.setAttribute("d", strand(at, -1));
      } else {
        const laid = Math.min(1, (ms - start) / WRITE_MS);
        wave.current?.setAttribute("d", laid < 1 ? voice({ ...at, laid }) : voice({ ...at, level: 0, values: undefined }));
        if (laid >= 1) {
          frame = 0;
          return;
        }
      }
      frame = requestAnimationFrame(draw);
    };
    const sync = () => {
      if (document.visibilityState === "hidden") {
        cancelAnimationFrame(frame);
        frame = 0;
      } else if (!frame) frame = requestAnimationFrame(draw);
    };
    sync();
    document.addEventListener("visibilitychange", sync);
    return () => {
      document.removeEventListener("visibilitychange", sync);
      cancelAnimationFrame(frame);
    };
  }, [moving, state, height]);

  // While it moves the loop owns the path, so this first drawing must not change under it.
  const drawnLevel = moving ? "live" : live.current.level;
  const drawnValues = moving ? "live" : values;
  const [first, second] = useMemo(() => {
    const at = { height, t: T_STILL, level: live.current.level, values: live.current.values };
    // At rest: the ink line and its echo, a quiet wave that breathes (CSS only, no frames asked for).
    if (state === "rest") return [voice({ ...at, level: 0.45, values: undefined }), voice({ ...at, t: T_STILL + 1.4, level: 0.3, values: undefined })];
    if (state === "listening") return [voice(at), null];
    if (state === "context") return [strand(at, 1), strand(at, -1)];
    if (state === "thinking") return [packet(height, W / 2), null];
    // writing ends flat; without motion it starts that way.
    if (state === "writing") return [moving ? voice(at) : voice({ ...at, level: 0, values: undefined }), null];
    return [null, null];
  }, [state, height, moving, drawnLevel, drawnValues]);

  const m = height / 2;
  const done = clamp01(level ?? 0);
  const progress = state === "progress";
  const filled = progress || state === "timer";
  const named = label !== "";
  const spoken = spans?.map((s) => {
    const from = Math.round(clamp01(s.from) * W);
    const end = Math.round(clamp01(s.to) * W);
    // A hair of space between neighbours, where there is room to give one.
    return { voice: s.voice, from, to: Math.max(from + 1.5, end - (end - from > 3 ? 1 : 0)) };
  });
  const base =
    state === "error"
      ? broken(height)
      : state === "empty"
        ? bump(height)
        : spoken?.length
          ? silence(height, spoken.map((s) => [s.from, s.to] as const))
          : flatLine(height);
  return (
    <svg
      className={cx("w-line", className)}
      data-state={state}
      data-live={isLive === false ? "false" : undefined}
      viewBox={`0 0 ${W} ${height}`}
      height={height}
      preserveAspectRatio="none"
      fill="none"
      role={named ? (progress ? "progressbar" : "img") : undefined}
      aria-label={named ? label : undefined}
      aria-hidden={named ? undefined : true}
      aria-valuemin={progress && named ? 0 : undefined}
      aria-valuemax={progress && named ? 100 : undefined}
      aria-valuenow={progress && named ? Math.round(done * 100) : undefined}
    >
      {first !== null && <path data-part="wave" ref={wave} d={first} vectorEffect="non-scaling-stroke" />}
      {second !== null && <path data-part="strand" ref={other} d={second} vectorEffect="non-scaling-stroke" />}
      {filled && <path data-part="track" d={flatLine(height)} vectorEffect="non-scaling-stroke" />}
      {filled && done > 0 && <path data-part="fill" d={flatLine(height, done * W)} vectorEffect="non-scaling-stroke" />}
      {first === null && !filled && base !== "" && <path data-part="base" d={base} vectorEffect="non-scaling-stroke" />}
      {spoken?.map((s, i) => (
        <path
          key={i}
          data-part="span"
          style={{ stroke: `var(--w-${s.voice})` }}
          d={stretch(height, s.from, s.to)}
          vectorEffect="non-scaling-stroke"
        />
      ))}
      {ticks?.map((at, i) => (
        <path
          key={i}
          data-part="tick"
          d={`M ${Math.round(clamp01(at) * W)} 1 V ${height - 1}`}
          vectorEffect="non-scaling-stroke"
        />
      ))}
    </svg>
  );
}
