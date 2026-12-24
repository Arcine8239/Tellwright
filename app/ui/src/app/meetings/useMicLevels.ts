import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";

/** The live meeting's recent sound levels, for the line; empty when none came in the last second. */
export function useMicLevels(liveId: number | null) {
  const [levels, setLevels] = useState<number[]>([]);
  useEffect(() => {
    if (liveId === null) return;
    let quiet: ReturnType<typeof setTimeout> | undefined;
    const off = listen<number>("meeting-level", (e) => {
      if (typeof e.payload !== "number" || Number.isNaN(e.payload)) return;
      // The square root, so ordinary speech (a small RMS) is seen on the line.
      const level = Math.min(1, Math.sqrt(Math.max(0, e.payload)));
      clearTimeout(quiet);
      quiet = setTimeout(() => setLevels([]), 1000);
      setLevels((recent) => [...recent, level].slice(-24));
    }).catch(() => () => {});
    return () => {
      clearTimeout(quiet);
      setLevels([]);
      void off.then((stop) => stop());
    };
  }, [liveId]);
  return levels;
}
