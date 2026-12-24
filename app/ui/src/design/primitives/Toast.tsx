import { useEffect, useRef, useState, type FocusEvent } from "react";
import { X } from "lucide-react";
import { Button } from "./Button";
import { cx } from "./cx";

export interface ToastProps {
  message: string;
  /** The one action ("Undo"). It runs, then the toast closes. */
  actionLabel?: string;
  onAction?: () => void;
  /** Called when the time is up, Esc is pressed, the action ran, or the close button is used. */
  onDismiss: () => void;
  /** How long it stays. Default 6 s; an undo that lasts 30 s says 30 000. */
  durationMs?: number;
  /** Gives it a close button with this name (the button is absent without it). */
  dismissLabel?: string;
  className?: string;
}

/**
 * A short, polite notice with at most one action. It never takes focus. The clock stops while the
 * pointer is over it or focus is inside it (WCAG 2.2.1) and goes on with what was left. Esc closes it
 * from inside. The host places it (a fixed corner, above everything: `--w-z-toast`).
 */
export function Toast({ message, actionLabel, onAction, onDismiss, durationMs = 6000, dismissLabel, className }: ToastProps) {
  const [hover, setHover] = useState(false);
  const [focus, setFocus] = useState(false);
  const paused = hover || focus;
  const left = useRef(durationMs);
  const dismiss = useRef(onDismiss);
  dismiss.current = onDismiss;

  // A new message gets its whole time.
  useEffect(() => {
    left.current = durationMs;
  }, [message, durationMs]);

  useEffect(() => {
    if (paused) return;
    const startedAt = Date.now();
    const id = setTimeout(() => dismiss.current(), left.current);
    return () => {
      clearTimeout(id);
      left.current = Math.max(0, left.current - (Date.now() - startedAt));
    };
  }, [paused, message, durationMs]);

  const leaveFocus = (e: FocusEvent<HTMLDivElement>) => {
    if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setFocus(false);
  };

  return (
    <div
      role="status"
      className={cx("w-toast", className)}
      onMouseEnter={() => setHover(true)}
      onMouseLeave={() => setHover(false)}
      onFocus={() => setFocus(true)}
      onBlur={leaveFocus}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.stopPropagation();
          onDismiss();
        }
      }}
    >
      <span className="w-toast__message">{message}</span>
      {actionLabel && (
        <Button
          size="sm"
          variant="ghost"
          onClick={() => {
            onAction?.();
            onDismiss();
          }}
        >
          {actionLabel}
        </Button>
      )}
      {dismissLabel && (
        <button type="button" className="w-toast__close" aria-label={dismissLabel} onClick={onDismiss}>
          <X size={14} aria-hidden />
        </button>
      )}
    </div>
  );
}
