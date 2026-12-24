import { commands } from "@/bindings";

/**
 * A-a: the core keeps a newly built main window hidden until the UI says its page is built (or for at
 * most 1.5 s), so opening Whisper from the tray never shows a blank window. The word goes once, right
 * after React's first commit: a hidden window runs scripts but no animation frames, so waiting for a
 * frame would only wait for the fallback, and the core already paints the window in the theme's ground.
 * A failed call is dropped: the core's fallback shows the window anyway.
 */
export function makeReadySignal(call: () => Promise<unknown>): () => void {
  let sent = false;
  return () => {
    if (sent) return;
    sent = true;
    void call().catch(() => {});
  };
}

/** The main window's signal: main_window_ready() (Dict Backend). */
export const signalMainWindowReady = makeReadySignal(() => commands.mainWindowReady());
