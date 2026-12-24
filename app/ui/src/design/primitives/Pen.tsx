// The pen marks (5-DAYLIGHT section 0). Each is drawn once, on its event, then stays still; with
// reduced motion it is simply there. Nobody draws a second version of these.
import { useLayoutEffect, useRef, type ReactNode } from "react";
import { still } from "../motion";
import { cx } from "./cx";

const SWASHES = ["M4 14C48 5 120 6 196 9", "M3 10c60 6 130 4 194-1", "M4 13C60 3 90 17 196 8"] as const;

/** The yellow highlighter stroke under a page title. The title is `position: relative`. */
export function Swash({ shape = 0, className }: { shape?: number; className?: string }) {
  return (
    <svg className={cx("w-swash", className)} viewBox="0 0 200 22" preserveAspectRatio="none" aria-hidden="true">
      <path d={SWASHES[Math.abs(Math.trunc(shape)) % SWASHES.length]} vectorEffect="non-scaling-stroke" />
    </svg>
  );
}

/**
 * A page title over the stroke, as wide as its words (its last line's, when it wraps). Page and
 * PageHeading draw it for their pages.
 */
export const PenTitle = ({ children, shape }: { children: ReactNode; shape?: number }) => {
  const box = useRef<HTMLSpanElement>(null);
  useLayoutEffect(() => {
    const el = box.current!;
    const measure = () => {
      const words = document.createRange();
      words.setStart(el, 0);
      words.setEndBefore(el.lastChild!);
      // A test page lays nothing out: the CSS falls back to the title's own width.
      const rects = Array.from(words.getClientRects?.() ?? []);
      const bottom = Math.max(...rects.map((r) => r.bottom));
      const line = rects.filter((r) => r.bottom > bottom - 4);
      if (!line.length) return;
      const left = Math.min(...line.map((r) => r.left));
      el.style.setProperty("--w-line-x", `${left - el.getBoundingClientRect().left}px`);
      el.style.setProperty("--w-line-w", `${Math.max(...line.map((r) => r.right)) - left}px`);
    };
    measure();
    if (typeof ResizeObserver !== "function") return;
    const watch = new ResizeObserver(measure);
    watch.observe(el);
    return () => watch.disconnect();
  });
  return (
    <span ref={box} className="w-pen-title">
      {children}
      <Swash shape={shape} />
    </span>
  );
};

/** One hand-drawn ring round a number that needs the user; one a page. Its parent is `position: relative`. */
export function Ring({ className }: { className?: string }) {
  return (
    <svg className={cx("w-ring", className)} viewBox="0 0 100 50" preserveAspectRatio="none" aria-hidden="true">
      <path
        d="M58 4C22 0 3 12 5 27s34 21 60 17 34-24 22-33S50 3 34 8"
        vectorEffect="non-scaling-stroke"
      />
    </svg>
  );
}

/** The ink tick written through a ticked box and past its edge. Render it only while ticked. */
export function InkTick({ className }: { className?: string }) {
  return (
    <svg className={cx("w-inktick", className)} viewBox="0 0 32 32" aria-hidden="true">
      <path d="M6 18c3 2 5 5 6 8C15 17 21 8 30 2" />
    </svg>
  );
}

/**
 * The answer written where the buttons were. SAFETY: render "yes" only after the core has really
 * accepted the approval, never on the click. `label` is what a screen reader hears.
 */
export function Signature({ label, declined, className }: { label: string; declined?: boolean; className?: string }) {
  return (
    <svg className={cx("w-signature", className)} viewBox="0 0 210 64" role="img" aria-label={label}>
      <path
        d={
          declined
            ? "M8 38c30-5 60-4 92-7"
            : "M8 40C20 8 40 2 38 22S16 58 26 54s22-34 30-34-6 26 2 26 14-20 20-20-6 20 2 20 12-18 18-18-2 18 6 18 16-30 26-30-14 34 0 32 20-16 30-18 24 6 40-2"
        }
      />
    </svg>
  );
}

/** The Tellwright mark (brand/tellwright-mark.svg): ink, yellow on dark. */
export function Mark({ size = 24, tile, className }: { size?: number; tile?: boolean; className?: string }) {
  // `tile`: the app icon (brand/tellwright-icon.svg), ink on the yellow square in both themes.
  const slit = tile ? "var(--w-yellow)" : "var(--w-surface)";
  return (
    <svg className={cx("w-mark", tile && "w-mark--tile", className)} width={size} height={size} viewBox="0 0 100 100" aria-hidden="true">
      {tile && <rect width="100" height="100" rx="23" fill="var(--w-yellow)" />}
      <path d="M19 37c7-14 18-15 31-5s24 8 31-6" fill="none" stroke="currentColor" strokeWidth="12.5" strokeLinecap="round" />
      <path fill="currentColor" d="M43.5 34h13v17L63 61 50 87 37 61l6.5-10z" />
      <path d="M50 65v18" stroke={slit} strokeWidth="3.4" strokeLinecap="round" />
      <circle cx="50" cy="62" r="4" fill={slit} />
    </svg>
  );
}

/** An ink blot spreading from the pointer on a press: `onPointerDown={blot}`. */
export function blot(e: { currentTarget: HTMLElement; clientX: number; clientY: number }) {
  if (still()) return;
  const host = e.currentTarget;
  const box = host.getBoundingClientRect();
  const drop = document.createElement("i");
  drop.className = "w-blot";
  drop.setAttribute("aria-hidden", "true");
  drop.style.left = `${e.clientX - box.left - 8}px`;
  drop.style.top = `${e.clientY - box.top - 8}px`;
  drop.addEventListener("animationend", () => drop.remove());
  host.append(drop);
}
