import { useCallback, useEffect, useRef, useState, type RefObject } from "react";
import { emit, listen } from "@tauri-apps/api/event";
import { finished } from "@/agent/mood";
import { readQuick } from "@/agent/quickData";
import type { AgentState } from "@/agent/state";

// What keeps the character alive without costing anything at rest: short bursts on timers, no loop of
// its own, and nothing while the window is hidden.

/** Idle with no pointer near for this long: asleep. */
export const SLEEP_AFTER = 120_000;

const still = () => window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false;

/** A flag that goes off again after `ms`. */
export function useTimed(ms: number): [boolean, () => void] {
  const [n, setN] = useState(0);
  const [on, setOn] = useState(false);
  useEffect(() => {
    if (!n) return;
    setOn(true);
    const id = setTimeout(() => setOn(false), ms);
    return () => clearTimeout(id);
  }, [n, ms]);
  return [on, useCallback(() => setN((v) => v + 1), [])];
}

/**
 * Once when a job finishes: `cheer` if it went through with nothing failed, refused or stopped, else
 * `nod`. A read that fails nods.
 */
export function useCheer(agent: AgentState | null, cheer: () => void, nod: () => void) {
  const before = useRef<AgentState | null>(null);
  useEffect(() => {
    if (agent && finished(before.current, agent)) void readQuick().then((r) => (r?.clean_end ? cheer() : nod()));
    before.current = agent;
  }, [agent, cheer, nod]);
}

/** True after `SLEEP_AFTER` of rest; the pointer over the window wakes it. */
export function useSleep(resting: boolean) {
  const [asleep, setAsleep] = useState(false);
  useEffect(() => {
    setAsleep(false);
    if (!resting) return;
    let id = setTimeout(() => setAsleep(true), SLEEP_AFTER);
    const wake = () => {
      clearTimeout(id);
      setAsleep(false);
      id = setTimeout(() => setAsleep(true), SLEEP_AFTER);
    };
    window.addEventListener("pointermove", wake);
    window.addEventListener("pointerdown", wake);
    return () => {
      clearTimeout(id);
      window.removeEventListener("pointermove", wake);
      window.removeEventListener("pointerdown", wake);
    };
  }, [resting]);
  return asleep;
}

/** A blink every 5 to 8 seconds, none while hidden, asleep or with animations off. */
export function useBlink(awake: boolean) {
  const [blinking, setBlinking] = useState(false);
  useEffect(() => {
    if (!awake || still()) return;
    let id: ReturnType<typeof setTimeout>;
    const next = () => {
      id = setTimeout(() => {
        setBlinking(true);
        id = setTimeout(() => {
          setBlinking(false);
          next();
        }, 130);
      }, 5000 + Math.random() * 3000);
    };
    const seen = () => {
      clearTimeout(id);
      setBlinking(false);
      if (!document.hidden) next();
    };
    seen();
    document.addEventListener("visibilitychange", seen);
    return () => {
      clearTimeout(id);
      setBlinking(false);
      document.removeEventListener("visibilitychange", seen);
    };
  }, [awake]);
  return blinking;
}

/** The eyes look at the pointer while it is over the window (--look-x, --look-y on the icon). */
export function useEyes(icon: RefObject<HTMLElement>) {
  useEffect(() => {
    const set = (x: number, y: number) => {
      icon.current?.style.setProperty("--look-x", `${x.toFixed(1)}px`);
      icon.current?.style.setProperty("--look-y", `${y.toFixed(1)}px`);
    };
    const look = (e: PointerEvent) => {
      const box = icon.current?.getBoundingClientRect();
      if (!box || still()) return;
      const x = e.clientX - box.left - box.width / 2;
      const y = e.clientY - box.top - box.height / 2;
      const far = Math.hypot(x, y) || 1;
      const reach = Math.min(7, far / 22);
      set((x / far) * reach, (y / far) * reach);
    };
    const away = () => set(0, 0);
    window.addEventListener("pointermove", look);
    document.addEventListener("pointerleave", away);
    return () => {
      window.removeEventListener("pointermove", look);
      document.removeEventListener("pointerleave", away);
    };
  }, [icon]);
}

/**
 * Which corner of its window the core has put the character in, whether it was just let go, and
 * whether to hold still (a full-screen app is in front).
 */
export function usePlace() {
  const [place, setPlace] = useState({ right: true, bottom: true, dropped: false, still: false });
  const [settled, settle] = useTimed(450);
  useEffect(() => {
    const unlisten = listen<{ right: boolean; bottom: boolean; dropped: boolean; still: boolean }>("agent-icon-anchor", (e) => {
      setPlace(e.payload);
      if (e.payload.dropped) settle();
    });
    // The page asks once it listens: the core may have placed the window before it loaded.
    void unlisten.then(() => emit("agent-icon-ready")).catch(() => {});
    return () => {
      void unlisten.then((f) => f()).catch(() => {});
    };
  }, [settle]);
  return { right: place.right, bottom: place.bottom, still: place.still, dropped: settled };
}
