/** The Whisper mark: one stroke that draws a "w" and runs flat. It takes the text colour. */
export function Mark({ width = 28, title, className }: { width?: number; title?: string; className?: string }) {
  return (
    <svg
      className={className}
      width={width}
      height={(width * 18) / 34}
      viewBox="0 0 34 18"
      fill="none"
      stroke="currentColor"
      strokeWidth={2.4}
      strokeLinecap="round"
      strokeLinejoin="round"
      role={title ? "img" : undefined}
      aria-label={title}
      aria-hidden={title ? undefined : true}
    >
      <path d="M1 4c2 0 2 11 5 11s3-9 5.5-9 2.5 9 5.5 9 3-11 6-11 2 5 9.5 5" />
    </svg>
  );
}
