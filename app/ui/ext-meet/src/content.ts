import type { ReaderEvent } from "./events";
import { DEFAULT_TIMING, Reader } from "./reader";
import type { SelectorTable } from "./selectors/table";

const THROTTLE_MS = 250;
const TIMER_MS = 1000;

/**
 * Watches the call page and sends reader events. Reads on page changes (at most every 250 ms) and
 * on a 1 s timer, so captions settle and the heartbeat goes out on a quiet page. Returns stop().
 */
export function startReading(table: SelectorTable, sendEvent: (e: ReaderEvent) => void, doc: Document = document): () => void {
  let stopped = false;
  let scheduled: ReturnType<typeof setTimeout> | undefined;
  const reader = new Reader(doc, table, (e) => {
    if (stopped) return;
    try {
      sendEvent(e);
    } catch {
      // The extension was reloaded or updated under this page: this copy can never send again.
      stop();
    }
  }, DEFAULT_TIMING);

  const tick = () => {
    scheduled = undefined;
    if (!stopped) reader.tick(Date.now());
  };
  const observer = new MutationObserver(() => {
    scheduled ??= setTimeout(tick, THROTTLE_MS);
  });
  // Only the attributes the selector tables read (speaking classes, names, avatars, levels).
  observer.observe(doc.documentElement, {
    childList: true,
    subtree: true,
    characterData: true,
    attributes: true,
    attributeFilter: ["class", "aria-label", "aria-pressed", "data-audio-level", "data-self-name", "src"],
  });
  const timer = setInterval(tick, TIMER_MS);

  function stop() {
    stopped = true;
    observer.disconnect();
    clearInterval(timer);
    if (scheduled) clearTimeout(scheduled);
  }

  tick();
  return stop;
}
