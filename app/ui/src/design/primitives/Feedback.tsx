import type { CSSProperties, HTMLAttributes, ReactNode } from "react";
import type { ChipHue } from "./Chip";
import { cx } from "./cx";

export function Spinner({ label = "Loading", className }: { label?: string; className?: string }) {
  return <span className={cx("w-spinner", className)} role="status" aria-label={label} />;
}

export function Skeleton({ width, height = 14, className }: { width?: number | string; height?: number | string; className?: string }) {
  return <span className={cx("w-skeleton", className)} style={{ display: "block", width: width ?? "100%", height }} aria-hidden="true" />;
}

export interface ProgressProps {
  /** 0 to 100. Omit for an indeterminate shimmer. */
  value?: number;
  label: string;
  hue?: ChipHue;
  className?: string;
}

export function Progress({ value, label, hue, className }: ProgressProps) {
  if (value === undefined) return <Skeleton height={6} className={className} />;
  const v = Math.max(0, Math.min(100, value));
  return (
    <div
      className={cx("w-progress", className)}
      role="progressbar"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round(v)}
      data-hue={hue}
    >
      <div className="w-progress__bar" style={{ "--value": `${v}%` } as CSSProperties} />
    </div>
  );
}

export interface EmptyStateProps {
  title: string;
  body?: ReactNode;
  /** A drawn icon (lucide or authored SVG), never an emoji. */
  mark?: ReactNode;
  action?: ReactNode;
  className?: string;
}

/** Says what will appear here and the one thing to do about it. */
export function EmptyState({ title, body, mark, action, className }: EmptyStateProps) {
  return (
    <div className={cx("w-empty", className)}>
      {mark ? <span className="w-empty__mark" aria-hidden="true">{mark}</span> : null}
      <p className="w-empty__title">{title}</p>
      {body ? <p className="w-empty__body">{body}</p> : null}
      {action}
    </div>
  );
}

export interface PulseProps extends HTMLAttributes<HTMLDivElement> {
  /** Set true for one ripple; flip back to false (or remount) to fire again. */
  pulsing?: boolean;
  hue?: ChipHue;
}

/** Signature move: the AI confirms with a ripple and a wash, never with text. Wrap the pill. */
export function Pulse({ pulsing, hue = "lilac", className, ...rest }: PulseProps) {
  return <div className={cx("w-pulse", className)} data-pulsing={pulsing ? "true" : "false"} data-hue={hue} {...rest} />;
}

export interface WaveformProps {
  /** Mic levels, 0 to 1, oldest first. 12 to 24 bars reads best in the pill. */
  levels: readonly number[];
  idle?: boolean;
  hue?: ChipHue;
  className?: string;
}

/** Live mic level in the overlay pill. Decorative: the pill's own label says "Listening". */
export function Waveform({ levels, idle, hue = "live", className }: WaveformProps) {
  return (
    <span className={cx("w-wave", className)} data-idle={idle ? "true" : undefined} data-hue={hue} aria-hidden="true">
      {levels.map((l, i) => (
        <span key={i} className="w-wave__bar" style={{ "--level": Math.max(0, Math.min(1, l)) } as CSSProperties} />
      ))}
    </span>
  );
}
