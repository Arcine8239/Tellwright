import React from "react";

/** A calm "i" for notes that need nothing from the user. Colored by `currentColor`. */
export const NoticeInfoIcon: React.FC<{ className?: string }> = ({
  className,
}) => (
  <svg className={className} viewBox="0 0 16 16" aria-hidden="true">
    <circle cx="8" cy="8" r="8" fill="currentColor" />
    <path
      d="M8 4.2v.01"
      stroke="var(--color-background)"
      strokeWidth="2.2"
      strokeLinecap="round"
    />
    <path
      d="M8 7.4v4.4"
      stroke="var(--color-background)"
      strokeWidth="2"
      strokeLinecap="round"
    />
  </svg>
);
