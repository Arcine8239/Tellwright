// The line's geometry, in a box W wide (stretched to the element) and `height` pixels tall.

/** The line's own width; the SVG stretches it to whatever space it gets. */
export const W = 300;

const STEP = 2;
const n = (v: number) => Number(v.toFixed(2));
export const clamp01 = (v: number) => Math.min(1, Math.max(0, v || 0));

/** Quiet at both ends, full in the middle. */
const envelope = (x: number) => Math.max(0, Math.sin((Math.PI * x) / W)) ** 1.6;

const trace = (y: (x: number) => number, from = 0, to = W, step = STEP) => {
  let d = `M ${from} ${n(y(from))}`;
  for (let x = from + step; x < to; x += step) d += ` L ${n(x)} ${n(y(x))}`;
  return `${d} L ${to} ${n(y(to))}`;
};

/** Recent levels spread along the line, oldest at the left. Each has its say over about half a cycle (more when there
 * are only a few), so they shape the envelope and never put a corner in the wave. */
export const along = (values: readonly number[], x: number) => {
  const gap = W / Math.max(1, values.length - 1);
  const wide = Math.max(W / 14, gap * 0.6);
  let sum = 0;
  let weight = 0;
  for (let i = 0; i < values.length; i++) {
    const far = (x - i * gap) / wide;
    const w = Math.exp((-far * far) / 2);
    sum += clamp01(values[i]!) * w;
    weight += w;
  }
  return weight ? sum / weight : 0;
};

export interface Wave {
  height: number;
  /** Seconds. */
  t: number;
  level: number;
  values?: readonly number[];
  /** writing: how far from the left the wave has already lain down, 0 to 1. */
  laid?: number;
}

/** Cycles of the voice across the line, whatever its width. */
const CYCLES = 7;
/** How far it swings from flat: 80% of the height, top to bottom, at level 0.7; quiet speech still shows. */
const swing = (height: number, level: number) => {
  const m = height / 2;
  return Math.min(m - 1, m * 0.8 * (clamp01(level) / 0.7) ** 0.7);
};

/** The voice: listening, and writing as it lies down. */
export const voice = ({ height, t, level, values, laid = 0 }: Wave) => {
  const m = height / 2;
  return trace((x) => {
    if (laid > 0 && x <= laid * W) return m;
    const amp = values?.length ? along(values, x) : clamp01(level);
    return m + swing(height, amp) * envelope(x) * Math.sin((x / W) * CYCLES * 2 * Math.PI - t * 7);
  });
};

/** "Hey whisper": one of the two strands that cross (side 1 or -1). */
export const strand = ({ height, t, level }: Wave, side: 1 | -1) => {
  const m = height / 2;
  const amp = (m - 2) * (0.45 + 0.35 * clamp01(level));
  return trace((x) => m + side * amp * envelope(x) * Math.sin(x / 22 - t * 3));
};

/** Thinking: one slow wave packet travelling; `at` is its centre. */
export const packet = (height: number, at: number) => {
  const m = height / 2;
  return trace((x) => m - (m - 2) * 0.8 * Math.exp(-(((x - at) / 24) ** 2)) * Math.cos((x - at) / 9));
};

/** Where the packet is at time t: across, then round again. */
export const packetAt = (t: number) => ((t * 110) % (W + 80)) - 40;

/** Nothing here yet: a flat line with one bump. */
export const bump = (height: number) => {
  const m = height / 2;
  return trace((x) => m - (m - 3) * Math.exp(-(((x - W / 2) / 14) ** 2)));
};

export const flatLine = (height: number, to = W) => `M 0 ${n(height / 2)} H ${n(to)}`;

/** A number from 0 to 1, the same every time for the same stretch and well apart for neighbours (golden ratio steps). */
const seeded = (a: number) => (a * 0.618034) % 1;

/** One voice's stretch: its own small still wave, taller or lower by where it falls. */
export const stretch = (height: number, from: number, to: number) => {
  const m = height / 2;
  const amp = (m - 2) * (0.25 + 0.65 * seeded(from));
  const long = to - from;
  // A turn too short for a whole ripple is one bump: it must never draw as flat as silence.
  const turn = Math.max(1 / 2.2, Math.PI / long);
  return trace((x) => m + amp * Math.sin((Math.PI * (x - from)) / long) * Math.sin((x - from) * turn), from, to, Math.min(1.5, long / 2));
};

/** The flat hairline of silence: the line wherever no voice speaks. */
export const silence = (height: number, spoken: readonly (readonly [number, number])[]) => {
  const m = n(height / 2);
  const parts: string[] = [];
  let at = 0;
  for (const [from, to] of [...spoken].sort((a, b) => a[0] - b[0])) {
    if (from > at) parts.push(`M ${at} ${m} H ${from}`);
    at = Math.max(at, to);
  }
  if (at < W) parts.push(`M ${at} ${m} H ${W}`);
  return parts.join(" ");
};

/** A gap in the middle with an end tick on each side. */
export const broken = (height: number) => {
  const m = height / 2;
  const [a, b] = [n(W * 0.45), n(W * 0.55)];
  const tickAt = (x: number) => `M ${x} ${n(m - 4)} V ${n(m + 4)}`;
  return `M 0 ${n(m)} H ${a} ${tickAt(a)} ${tickAt(b)} M ${b} ${n(m)} H ${W}`;
};
