import { Fragment } from "react";
import { cx } from "./cx";

/** The keys of a combo: "Ctrl+Shift+Space" is three keys, and "Ctrl++" is Ctrl and the plus key. */
function keysOf(combo: string): string[] {
  const raw = combo.split("+");
  const parts: string[] = [];
  for (let i = 0; i < raw.length; i++) {
    const k = raw[i].trim();
    if (k) parts.push(k);
    else if (i + 1 < raw.length && !raw[i + 1].trim()) {
      parts.push("+");
      i++;
    }
  }
  return parts;
}

/** A key or a combo ("Ctrl+Shift+Space"). Screen readers hear the whole combo once. */
export function Kbd({ keys, className }: { keys: string; className?: string }) {
  const parts = keysOf(keys);
  return (
    <span
      className={cx("w-kbd-group", className)}
      aria-label={parts.map((k) => (k === "+" ? "Plus" : k)).join(" plus ")}
      role="img"
    >
      {parts.map((k, i) => (
        <Fragment key={i}>
          <kbd className="w-kbd" aria-hidden="true">
            {k}
          </kbd>
        </Fragment>
      ))}
    </span>
  );
}
