import type { Pairing, ReaderEvent } from "./events";
import type { SendResult } from "./post";

/**
 * The service worker's posting: adds the browser tab to each event, posts one at a time in the
 * order they came, and shows each result. Returns `forward(event, tab)`.
 */
export function forwarder(
  getPairing: () => Promise<Pairing | null>,
  send: (e: ReaderEvent, p: Pairing | null) => Promise<SendResult>,
  show: (r: SendResult) => void,
) {
  let queue: Promise<unknown> = Promise.resolve();
  return (event: ReaderEvent, tab?: number): Promise<SendResult> => {
    const next = queue.then(async () => {
      const result = await send(tab === undefined ? event : { ...event, tab }, await getPairing());
      show(result);
      return result;
    });
    queue = next.catch(() => {});
    return next;
  };
}
