import { useLayoutEffect, useState } from "react";

/** A title's stroke is as wide as its last line, which CSS can't say of wrapped text: the width of
 *  the heading's words is measured and left in `--last-line`. */
export function useLastLine(words: string) {
  // The element in state, not a ref: the heading only exists once the meeting has been read.
  const [heading, setHeading] = useState<HTMLHeadingElement | null>(null);
  useLayoutEffect(() => {
    if (!heading || typeof ResizeObserver === "undefined") return;
    const measure = () => {
      const text = heading.querySelector("button")?.firstChild;
      if (!text) return;
      const range = document.createRange();
      range.selectNodeContents(text);
      const lines = range.getClientRects?.();
      const last = lines?.[lines.length - 1];
      if (last?.width) heading.style.setProperty("--last-line", `${Math.ceil(last.width)}px`);
    };
    measure();
    void document.fonts?.ready.then(measure);
    const seen = new ResizeObserver(measure);
    seen.observe(heading);
    return () => seen.disconnect();
  }, [heading, words]);
  return setHeading;
}
