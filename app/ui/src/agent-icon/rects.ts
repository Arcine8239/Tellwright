import { useCallback, useEffect, useLayoutEffect, useRef, type RefObject } from "react";
import { emit } from "@tauri-apps/api/event";

/**
 * Same contract as the dictation overlay's `overlay-rects`: `{ rects: [{x, y, width, height}] }` in
 * physical px relative to the window's client area; `[]` means nothing is clickable. The core makes
 * the agent-icon window big enough for the wheel and passes clicks through everywhere else.
 */
export const AGENT_ICON_RECTS_EVENT = "agent-icon-rects";

/** Reports every button and card (`data-hit`) under `root` after each render and resize; only changes are sent. */
export function useClickableRects(root: RefObject<HTMLElement>, deps: unknown[]) {
  const last = useRef<string | null>(null);
  const report = useCallback(() => {
    const dpr = window.devicePixelRatio || 1;
    const rects = Array.from(root.current?.querySelectorAll("button, [data-hit]") ?? [], (el) => {
      const r = el.getBoundingClientRect();
      return {
        x: Math.round(r.left * dpr),
        y: Math.round(r.top * dpr),
        width: Math.round(r.width * dpr),
        height: Math.round(r.height * dpr),
      };
    }).filter((r) => r.width > 0 && r.height > 0);
    const key = JSON.stringify(rects);
    if (key === last.current) return;
    last.current = key;
    void emit(AGENT_ICON_RECTS_EVENT, { rects }).catch(() => {});
  }, [root]);

  useLayoutEffect(report, [report, ...deps]);
  // Re-report on every open, close and page change of the wheel, whatever caused it.
  useEffect(() => {
    const el = root.current;
    if (!el) return;
    const mo = new MutationObserver(report);
    mo.observe(el, { subtree: true, childList: true, attributes: true });
    return () => mo.disconnect();
  }, [report, root]);
  // The wheel's petals fan out with a transform animation: measure again once they settle.
  useEffect(() => {
    window.addEventListener("resize", report);
    document.addEventListener("animationend", report);
    document.addEventListener("transitionend", report);
    // Insurance (vf-80, now fixed in the core): send again when the window is shown. Only
    // visibility: the window isn't focusable, so a focus event never comes (vf-106).
    const resend = () => {
      if (document.visibilityState !== "visible") return;
      last.current = null;
      report();
    };
    document.addEventListener("visibilitychange", resend);
    return () => {
      document.removeEventListener("visibilitychange", resend);
      document.removeEventListener("transitionend", report);
      window.removeEventListener("resize", report);
      document.removeEventListener("animationend", report);
    };
  }, [report]);
}
