import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Line } from "@/design/line/Line";
import { SERIES } from "@/design/tokens";
import { clock } from "./model";
import type { TimeSpan } from "./timelineSpans";

interface TimelineProps {
  spans: TimeSpan[];
  /** Flag presses, in ms. */
  flags: number[];
  lengthMs: number;
  /** Speaker names, in the order `voice` counts. */
  names: string[];
  /** Read the transcript from `ms`. */
  onSeek: (ms: number) => void;
}

/** The meeting as one line, a colour per voice and a tick per flag. A slider: arrows move from voice
 *  to voice, Enter or a click reads the transcript from there. */
export const Timeline = ({ spans, flags, lengthMs, names, onSeek }: TimelineProps) => {
  const { t } = useTranslation();
  const [at, setAt] = useState(0);
  if (!spans.length || lengthMs <= 0) return null;
  const index = Math.min(at, spans.length - 1);
  const here = spans[index]!;
  const part = (ms: number) => Math.min(1, Math.max(0, ms / lengthMs));
  return (
    <div
      role="slider"
      tabIndex={0}
      // Time runs left to right in every language, like the line's drawing.
      dir="ltr"
      className="meeting-voices"
      aria-label={t("meetings.timeline.label")}
      aria-valuemin={0}
      aria-valuemax={Math.round(lengthMs / 1000)}
      aria-valuenow={Math.round(here.from / 1000)}
      aria-valuetext={[clock(here.from), names[here.voice]].filter(Boolean).join(" ")}
      onKeyDown={(e) => {
        const last = spans.length - 1;
        const next = { ArrowRight: index + 1, ArrowUp: index + 1, ArrowLeft: index - 1, ArrowDown: index - 1, Home: 0, End: last }[e.key];
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          onSeek(here.from);
        } else if (next !== undefined) {
          e.preventDefault();
          setAt(Math.min(last, Math.max(0, next)));
        }
      }}
      onClick={(e) => {
        const box = e.currentTarget.getBoundingClientRect();
        if (box.width) onSeek(Math.round(part(((e.clientX - box.left) / box.width) * lengthMs) * lengthMs));
      }}
    >
      <Line
        state="idle"
        height={48}
        label=""
        spans={spans.map((s) => ({ from: part(s.from), to: part(s.to), voice: SERIES[s.voice % SERIES.length]! }))}
        ticks={flags.map(part)}
      />
    </div>
  );
};
