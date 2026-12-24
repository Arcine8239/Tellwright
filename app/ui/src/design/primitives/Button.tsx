import { forwardRef, type ButtonHTMLAttributes, type ReactNode } from "react";
import { cx } from "./cx";
import { blot } from "./Pen";

export type ButtonVariant = "primary" | "secondary" | "ghost" | "danger";
export type ButtonSize = "sm" | "md" | "lg";

export interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: ButtonVariant;
  size?: ButtonSize;
  /** Shows a spinner, sets aria-busy and blocks clicks; the label stays. */
  loading?: boolean;
  /** Leading icon. With no children the button is icon-only and needs `label`. */
  icon?: ReactNode;
  /** Accessible name; required for icon-only buttons. */
  label?: string;
}

/** The one button. Primary (tide) only for the action that moves the task on. */
export const Button = forwardRef<HTMLButtonElement, ButtonProps>(function Button(
  { variant = "secondary", size = "md", loading, icon, label, className, children, disabled, type = "button", onClick, onPointerDown, ...rest },
  ref,
) {
  // Loading keeps focus (aria-disabled, not disabled), so a click is swallowed here instead.
  const handleClick: typeof onClick = loading
    ? (e) => {
        e.preventDefault();
      }
    : onClick;
  const iconOnly = !children;
  return (
    <button
      ref={ref}
      type={type}
      className={cx(
        "w-btn",
        `w-btn--${variant}`,
        size !== "md" && `w-btn--${size}`,
        iconOnly && "w-btn--icon",
        className,
      )}
      aria-label={label}
      aria-busy={loading || undefined}
      aria-disabled={loading || undefined}
      disabled={disabled}
      onClick={handleClick}
      onPointerDown={(e) => {
        if (!loading) blot(e);
        onPointerDown?.(e);
      }}
      {...rest}
    >
      {loading ? <span className="w-spinner" aria-hidden="true" /> : icon}
      {children}
    </button>
  );
});
