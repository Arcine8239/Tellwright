import { forwardRef, type HTMLAttributes, type ReactNode, type Ref } from "react";
import { modeHue, type Hue } from "../tokens";
import { cx } from "./cx";

/** A voice, or one of the roles: "live" (happening now), "danger", "tide" (ink), "neutral". */
export type ChipHue = Hue | "live" | "danger" | "tide" | "neutral";

export interface ChipProps extends Omit<HTMLAttributes<HTMLElement>, "onClick"> {
  hue?: ChipHue;
  /** No leading dot. */
  plain?: boolean;
  /** Makes it a toggle button (filters, mode pickers). */
  pressed?: boolean;
  onClick?: () => void;
  title?: string;
  className?: string;
  children: ReactNode;
}

/** A small pebble label: modes, tags, filters. With onClick it becomes a toggle button. */
export const Chip = forwardRef<HTMLElement, ChipProps>(function Chip(
  { hue = "neutral", plain, pressed, onClick, className, children, ...rest },
  ref,
) {
  const cls = cx("w-chip", plain && "w-chip--plain", className);
  if (onClick) {
    return (
      <button
        {...rest}
        ref={ref as Ref<HTMLButtonElement>}
        type="button"
        className={cls}
        data-hue={hue}
        aria-pressed={pressed ?? undefined}
        onClick={onClick}
      >
        {children}
      </button>
    );
  }
  return (
    <span {...rest} ref={ref as Ref<HTMLSpanElement>} className={cls} data-hue={hue}>
      {children}
    </span>
  );
});

/** The mode label on the overlay and in lists: colour comes from the mode name. */
export function ModeChip({ mode, onClick, className }: { mode: string; onClick?: () => void; className?: string }) {
  return (
    <Chip hue={modeHue(mode)} onClick={onClick} className={className}>
      {mode}
    </Chip>
  );
}

export interface BadgeProps extends HTMLAttributes<HTMLSpanElement> {
  /** Omitted: a dot. Zero renders nothing. */
  count?: number;
  /** Coral and settles in: waiting approvals. */
  attention?: boolean;
}

/** Counts and the approval dot on the agent icon. */
export function Badge({ count, attention, className, ...rest }: BadgeProps) {
  if (count === 0) return null;
  const dot = count === undefined;
  return (
    <span className={cx("w-badge", attention && "w-badge--attention", dot && "w-badge--dot", className)} {...rest}>
      {dot ? null : count > 99 ? "99+" : count}
    </span>
  );
}

export interface StatusDotProps {
  hue?: ChipHue;
  /** A slow ping: something is running right now. */
  live?: boolean;
  className?: string;
  children?: ReactNode;
}

export function StatusDot({ hue = "neutral", live, className, children }: StatusDotProps) {
  return (
    <span className={cx("w-status", live && "w-status--live", className)} data-hue={hue}>
      <span className="w-status__dot" aria-hidden="true" />
      {children}
    </span>
  );
}
