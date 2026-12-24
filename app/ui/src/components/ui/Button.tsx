import React from "react";

interface ButtonProps extends React.ButtonHTMLAttributes<HTMLButtonElement> {
  variant?:
    | "primary"
    | "primary-soft"
    | "secondary"
    | "outline"
    | "warning"
    | "danger"
    | "danger-ghost"
    | "ghost";
  size?: "sm" | "md" | "lg";
}

/**
 * Settings' button, drawn as the app's one button (cross-screen C, CoS): the design primitive's
 * .w-btn, so it is the same height, shape and colours as a button on Dictation or Meetings. The
 * legacy variants keep their names for their callers and map onto the primitive's four: tide is only
 * for the action that moves the task on, so the softer legacy fills read as secondary.
 */
const VARIANT: Record<NonNullable<ButtonProps["variant"]>, string> = {
  primary: "w-btn--primary",
  "primary-soft": "w-btn--secondary",
  secondary: "w-btn--secondary",
  outline: "w-btn--secondary",
  warning: "w-btn--secondary",
  danger: "w-btn--danger",
  // A quiet remove: the ghost button, its words in the danger colour.
  "danger-ghost": "w-btn--ghost text-w-danger",
  ghost: "w-btn--ghost",
};
const SIZE: Record<NonNullable<ButtonProps["size"]>, string> = { sm: "w-btn--sm", md: "", lg: "w-btn--lg" };

export const Button: React.FC<ButtonProps> = ({
  children,
  className = "",
  variant = "primary",
  size = "md",
  ...props
}) => (
  <button
    className={["w-btn", VARIANT[variant], SIZE[size], className].filter(Boolean).join(" ")}
    {...props}
  >
    {children}
  </button>
);
