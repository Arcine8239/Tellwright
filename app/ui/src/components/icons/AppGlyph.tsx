/** The Whisper pebble (the same shape as the tray and app icons), drawn in the current colour. */
const AppGlyph = ({
  width,
  height,
  className,
}: {
  width?: number | string;
  height?: number | string;
  className?: string;
}) => (
  <svg
    width={width || 24}
    height={height || 24}
    viewBox="0 0 24 24"
    fill="currentColor"
    className={className}
    xmlns="http://www.w3.org/2000/svg"
    aria-hidden="true"
  >
    <path d="M4 13c0-4.4 3.6-8 8.3-8C17 5 20 7.8 20 11.6 20 16 16.6 19 12 19c-4.6 0-8-2.4-8-6z" />
  </svg>
);

export default AppGlyph;
