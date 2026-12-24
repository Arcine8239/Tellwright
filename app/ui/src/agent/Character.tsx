import { useEffect, useState, type CSSProperties } from "react";
import type { Mood } from "./mood";
import "./character.css";

// The agent as a living pen nib (brand/agent-character.svg): the wave on top is its arms, the
// breather hole its mouth, the slit runs to its tip. The mood says which extras are there;
// character.css moves them.

const SHELL = "M40 42h40c5 0 8 3 9 7l7 21c1 4 0 7-2 10L60 119 26 80c-2-3-3-6-2-10l7-21c1-4 4-7 9-7z";
const ARMS = "M11 47c12-25 31-27 50-9s37 13 48-12";
/** What it writes while it works, and the flourish it signs off with. */
const LINE = "M24 121c4-9 9-9 10-2s5 5 8-3 8-7 9 1 5 5 8-3 8-7 9 1 5 5 8-3 8-7 9 1 5 5 8-3 7-6 10 1";
const FLOURISH = "M16 122c22-10 30-6 26 0s12 4 24-3 14 0 12 3 14 2 28-6";
const CAP = "M34 44c0-26 10-40 26-40s26 14 26 40z";

/** Where each ink drop lands, from where it starts. */
const DROPS = Array.from({ length: 12 }, (_, i) => {
  const a = (i / 12) * 2 * Math.PI;
  const r = 52 + (i % 3) * 8;
  return { dx: Math.round(Math.cos(a) * r), dy: Math.round(Math.sin(a) * r), size: 2.6 + (i % 3) };
});

/** A drawing of sleep, not a word to translate. */
const SNORE = "z";

type Props = {
  mood: Mood;
  /** Goes true every few seconds while awake: one short sway or wave, so nothing loops at rest. */
  blinking?: boolean;
  /** The microphone's level, 0 to 1, while it listens. */
  level?: number;
};

export function Character({ mood, blinking, level = 0 }: Props) {
  const [beat, setBeat] = useState(0);
  useEffect(() => {
    if (blinking) setBeat((n) => n + 1);
  }, [blinking]);
  const mouth = mood === "talk" ? 1 + 1.4 * Math.min(1, Math.max(0, level)) : 1;

  return (
    <svg
      className="nib"
      viewBox="0 0 120 130"
      aria-hidden
      focusable="false"
      data-mood={mood}
      // Two names for the same burst: changing the name is what plays it again.
      data-beat={beat % 2 ? "a" : "b"}
      style={{ "--nib-mouth": mouth } as CSSProperties}
    >
      {mood === "oops" && <ellipse className="nib__blot" cx="60" cy="121" rx="38" ry="8" />}
      {mood === "work" && (
        <>
          <path className="nib__line-halo" pathLength={1} d={LINE} />
          <path className="nib__line" pathLength={1} d={LINE} />
        </>
      )}
      {mood === "happy" && (
        <>
          <path className="nib__flourish-halo" pathLength={1} d={FLOURISH} />
          <path className="nib__flourish" pathLength={1} d={FLOURISH} />
        </>
      )}

      <g className="nib__body">
        <path className="nib__shell" d={SHELL} />
        <path className="nib__slit" d="M60 95v19" />
        <g className="nib__arms">
          <path className="nib__arm-edge" d={ARMS} />
          <path className="nib__arm" d={ARMS} />
        </g>
        <g>
          {[46, 74].map((x) => (
            <g key={x} className="nib__eye">
              <ellipse className="nib__white" cx={x} cy="67" rx="9" ry="10.5" />
              <ellipse className="nib__pupil" cx={x} cy="68" rx="4.6" ry="6" />
            </g>
          ))}
        </g>
        <ellipse className="nib__mouth" cx="60" cy="88" rx="4.6" ry="5" />
        {mood === "sleep" && <path className="nib__cap" d={CAP} />}
      </g>

      {mood === "sleep" && (
        <g className="nib__snore">
          <text x="88" y="66" fontSize="18">
            {SNORE}
          </text>
          <text x="102" y="54" fontSize="13">
            {SNORE}
          </text>
        </g>
      )}
      {mood === "happy" && (
        <g className="nib__drops">
          {DROPS.map((d, i) => (
            <circle
              key={i}
              data-paper={i % 3 === 0 || undefined}
              cx="60"
              cy="72"
              r={d.size}
              style={{ "--dx": `${d.dx}px`, "--dy": `${d.dy}px` } as CSSProperties}
            />
          ))}
        </g>
      )}
    </svg>
  );
}
