import type { Rect } from "./events";

export interface Box {
  left: number;
  top: number;
  width: number;
  height: number;
}

export interface WindowMetrics {
  dpr: number;
  innerWidth: number;
  innerHeight: number;
  screenX: number;
  screenY: number;
}

export const windowMetrics = (): WindowMetrics => ({
  dpr: window.devicePixelRatio || 1,
  innerWidth: window.innerWidth,
  innerHeight: window.innerHeight,
  screenX: window.screenX,
  screenY: window.screenY,
});

/**
 * Where to draw the highlight for a physical screen rect, in this window's CSS px.
 * If the window is the rect (D1-WINDOWS places it there), fill it: screenX/Y can be stale under
 * mixed DPI in WebView2, so they are only the fallback for a window larger than the rect.
 */
export function highlightBox(rect: Rect, win: WindowMetrics): Box {
  const width = rect.width / win.dpr;
  const height = rect.height / win.dpr;
  if (Math.abs(width - win.innerWidth) < 2 && Math.abs(height - win.innerHeight) < 2) {
    return { left: 0, top: 0, width, height };
  }
  return { left: rect.x / win.dpr - win.screenX, top: rect.y / win.dpr - win.screenY, width, height };
}

/** A CSS-px box in this window as a physical-px rect relative to the window's client area. */
export const toPhysical = (b: Box, dpr: number): Rect => ({
  x: Math.round(b.left * dpr),
  y: Math.round(b.top * dpr),
  width: Math.round(b.width * dpr),
  height: Math.round(b.height * dpr),
});

/**
 * The area that takes clicks for an element inside a card that may still be gliding in: what is drawn
 * now, joined with where it will settle. `card` is the card's drawn box, `transform` and `origin` its
 * computed style (a scale and a move, as `wo-glide-in` uses). A click during the motion must not fall
 * through to the app behind.
 */
export function reachBox(drawn: Box, card: Box, transform: string, origin: string): Box {
  const [a = 0, b, c, d = 0, tx = 0, ty = 0] = (/^matrix\(([^)]+)\)$/.exec(transform)?.[1] ?? "").split(",").map(Number);
  if (b !== 0 || c !== 0 || !a || !d) return drawn;
  const [ox = 0, oy = 0] = origin.split(" ").map(parseFloat);
  const left = card.left - ox * (1 - a) - tx + (drawn.left - card.left) / a;
  const top = card.top - oy * (1 - d) - ty + (drawn.top - card.top) / d;
  const l = Math.min(drawn.left, left);
  const t = Math.min(drawn.top, top);
  return {
    left: l,
    top: t,
    width: Math.max(drawn.left + drawn.width, left + drawn.width / a) - l,
    height: Math.max(drawn.top + drawn.height, top + drawn.height / d) - t,
  };
}
