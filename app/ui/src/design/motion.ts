// Motion's few decisions that CSS can't make (motion.css has the rest).
import { useEffect, useState } from "react";

/** Reduced motion, or Windows' "animation effects" off: end states at once, no waits for them. */
export const still = () => window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false;

const visited = new Set<string>();

/** True while this list is on its first visit since the window opened, so its rows rise in once. */
export function useFirstVisit(id: string): boolean {
  const [first] = useState(() => !visited.has(id));
  useEffect(() => {
    visited.add(id);
  }, [id]);
  return first;
}
