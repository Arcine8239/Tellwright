import React from "react";

interface InputProps extends React.InputHTMLAttributes<HTMLInputElement> {
  variant?: "default" | "compact";
}

/**
 * Settings' text field, drawn as the app's one field (cross-screen C, CoS): the design primitive's
 * .w-input (34px, regular weight, the surface fill and tide focus ring); compact is the small field.
 */
export const Input: React.FC<InputProps> = ({ className = "", variant = "default", ...props }) => (
  <input
    className={["w-input", variant === "compact" && "w-input--sm", className].filter(Boolean).join(" ")}
    {...props}
  />
);
