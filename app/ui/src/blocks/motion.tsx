// How blocks move. Three things only: a number that changes rolls, a row that comes, goes or changes place is
// followed by the eye, and a mark that is reached gives one spring. Everything here is one-shot, moves only
// transform and opacity, and does nothing at all in a hidden window or when the user asked for less motion:
// the end state is what React has already drawn.
import {
  Component,
  createElement,
  createRef,
  useEffect,
  useRef,
  useState,
  type CSSProperties,
  type HTMLAttributes,
  type ReactNode,
  type RefObject,
} from "react";
import { rollCells, rollsUp } from "./logic";

/** The token's own spring (design/tokens.css --w-spring), for the few movements CSS can't start. */
export const SPRING =
  "linear(0, 0.009, 0.035 2.1%, 0.141, 0.281 6.7%, 0.723 12.9%, 0.938 16.7%, 1.017, 1.077, 1.104 24.3%, 1.107, 1.092 29.7%, 1.02 38%, 0.99 45%, 0.988 50%, 0.997 60%, 1.002 72%, 1)";
const SPRING_MS = 550;
/** Leaving is quicker than arriving. */
const LEAVE_MS = 200;
const LEAVE = "cubic-bezier(0.4, 0, 1, 1)";

/** True only when someone can see it and hasn't asked for less motion. */
export const canMove = () =>
  typeof window !== "undefined" &&
  document.visibilityState !== "hidden" &&
  !window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;

const play = (el: HTMLElement, frames: Keyframe[], duration: number, easing: string) =>
  // Not in a test DOM, which has no animations.
  typeof el.animate === "function" ? el.animate(frames, { duration, easing }) : undefined;

/* ---------- the first look ---------- */

const met = new Set<string>();
/** How long a block's own entrance may take: the last row's delay and its spring. */
const ENTER_MS = 1200;

/**
 * True while a block draws itself in: once in a session for each block, never in a hidden window. After
 * that the same block, seen again on another visit, is simply there.
 */
export function useEntrance(key: string): boolean {
  const [on, setOn] = useState(() => canMove() && !met.has(key));
  useEffect(() => {
    met.add(key);
    if (!on) return;
    const id = window.setTimeout(() => setOn(false), ENTER_MS);
    return () => window.clearTimeout(id);
  }, [key, on]);
  return on;
}

/* ---------- numbers ---------- */

/**
 * A number (or a clock) that rolls to its new value, digit by digit. Until it first changes it is plain text,
 * and what is read aloud and copied is always the plain text.
 */
export function Roll({ text }: { text: string }) {
  const [at, setAt] = useState<{ text: string; from?: string }>({ text });
  if (at.text !== text) {
    const rolls = canMove() && text.length <= 16 && /\d/.test(text) && /\d/.test(at.text);
    setAt({ text, from: rolls ? at.text : undefined });
  }
  if (at.from === undefined || at.text !== text) return <>{text}</>;
  const up = rollsUp(at.from, text);
  return (
    <span className="wb-roll" data-up={up || undefined} onAnimationEnd={(e) => e.animationName === "wb-roll-in" && setAt({ text })}>
      <span className="wb-roll-text">{text}</span>
      <span className="wb-roll-cells" aria-hidden>
        {rollCells(at.from, text).map((c, i, all) => (
          // From the right, so a digit keeps its cell when the number grows. The text is in the key: a second
          // change during the first starts from the digits that are there.
          <span key={`${text}:${all.length - i}`} className={c.was === undefined ? undefined : "is-new"}>
            {c.was && <i>{c.was}</i>}
            <b>{c.now}</b>
          </span>
        ))}
      </span>
    </span>
  );
}

/** One spring on an element at the moment `on` turns true, never when it starts out true. */
export function usePop<T extends HTMLElement>(on: boolean): RefObject<T> {
  const ref = useRef<T>(null);
  const was = useRef(on);
  useEffect(() => {
    if (on && !was.current && ref.current && canMove()) play(ref.current, [{ transform: "scale(0.86)" }, { transform: "none" }], SPRING_MS, SPRING);
    was.current = on;
  }, [on]);
  return ref;
}

/* ---------- rows ---------- */

/** More rows than this change at once without movement: nobody can follow them. */
const FOLLOW_MAX = 60;

type Place = { el: HTMLElement; x: number; y: number; w: number; h: number };

function places(root: HTMLElement): Map<string, Place> {
  const base = root.getBoundingClientRect();
  const out = new Map<string, Place>();
  for (const el of root.querySelectorAll<HTMLElement>("[data-row]:not([data-gone])")) {
    const r = el.getBoundingClientRect();
    out.set(el.dataset.row!, { el, x: r.left - base.left, y: r.top - base.top, w: r.width, h: r.height });
  }
  return out;
}

/** A picture of the row that left, folding away over the place it had. The row itself is already gone. */
function foldAway(root: HTMLElement, p: Place, ticked: boolean) {
  if (typeof root.animate !== "function") return;
  const ghost = p.el.cloneNode(true) as HTMLElement;
  ghost.dataset.gone = "";
  ghost.setAttribute("aria-hidden", "true");
  ghost.setAttribute("inert", "");
  for (const el of [ghost, ...ghost.querySelectorAll<HTMLElement>("[id]")]) el.removeAttribute("id");
  // It left because it was ticked, so it leaves ticked and struck.
  const box = ghost.querySelector<HTMLInputElement>("input[type=checkbox]");
  if (ticked && box) box.checked = true;
  Object.assign(ghost.style, {
    position: "absolute",
    left: `${p.x + root.scrollLeft}px`,
    top: `${p.y + root.scrollTop}px`,
    width: `${p.w}px`,
    height: `${p.h}px`,
    margin: "0",
    pointerEvents: "none",
    transformOrigin: "50% 0",
  });
  root.appendChild(ghost);
  const gone = play(ghost, [{ opacity: 1, transform: "none" }, { opacity: 0, transform: "perspective(600px) rotateX(-70deg)" }], LEAVE_MS, LEAVE)!;
  gone.onfinish = gone.oncancel = () => ghost.remove();
}

type RowsProps = HTMLAttributes<HTMLElement> & {
  as?: "ul" | "ol" | "div" | "tbody" | "dl";
  /** Every row's key, in order. A row is any element inside with that key as `data-row`. */
  order: string[];
  /** The rows not listed because they are done. */
  ticked?: ReadonlySet<string>;
  /** A table keeps its rows' boxes, so one that leaves can't be drawn over it. */
  fold?: boolean;
  style?: CSSProperties;
  children: ReactNode;
};

/** A list whose rows are followed by the eye: a new one springs in, one that leaves folds away, the rest slide. */
export class Rows extends Component<RowsProps> {
  private root = createRef<HTMLElement>();

  // The one place React lets us see the old layout just before it changes.
  getSnapshotBeforeUpdate(prev: RowsProps) {
    const { order } = this.props;
    const same = prev.order.length === order.length && prev.order.every((k, i) => k === order[i]);
    if (same || !this.root.current || Math.max(prev.order.length, order.length) > FOLLOW_MAX || !canMove()) return null;
    return places(this.root.current);
  }

  componentDidUpdate(_props: RowsProps, _state: unknown, before: Map<string, Place> | null) {
    const root = this.root.current;
    if (!before || !root) return;
    const after = places(root);
    for (const [key, p] of after) {
      const was = before.get(key);
      if (!was) play(p.el, [{ opacity: 0, transform: "translateY(-12px) scale(0.96)" }, { opacity: 1, transform: "none" }], SPRING_MS, SPRING);
      else if (Math.abs(was.x - p.x) + Math.abs(was.y - p.y) > 1)
        play(p.el, [{ transform: `translate(${was.x - p.x}px, ${was.y - p.y}px)` }, { transform: "none" }], SPRING_MS, SPRING);
    }
    if (this.props.fold !== false) for (const [key, p] of before) if (!after.has(key)) foldAway(root, p, !!this.props.ticked?.has(key));
  }

  render() {
    const { as = "ul", order: _order, fold: _fold, ticked: _ticked, className, children, ...rest } = this.props;
    return createElement(as as string, { ...rest, ref: this.root, className: `wb-rowset ${className ?? ""}`.trim() }, children);
  }
}

/** The picked tab's pill, sliding over from the tab picked before it. */
export function useSlide<T extends HTMLElement>(at: number): RefObject<T> {
  const ref = useRef<T>(null);
  const last = useRef<{ at: number; x: number; w: number }>();
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const tab = el.parentElement!;
    const now = { at, x: tab.offsetLeft, w: tab.offsetWidth };
    const was = last.current;
    last.current = now;
    if (!was || was.at === at || !now.w || !canMove()) return;
    play(el, [{ transform: `translateX(${was.x - now.x}px) scaleX(${was.w / now.w})` }, { transform: "none" }], SPRING_MS, SPRING);
  }, [at]);
  return ref;
}
