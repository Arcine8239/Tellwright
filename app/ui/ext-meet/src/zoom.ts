// Content script for the Zoom web client (app.zoom.us/wc/*), in every frame.
import { ext, type ReaderMessage } from "./chrome";
import { startReading } from "./content";
import { zoom } from "./selectors/zoom";

startReading(zoom, (event) => {
  // A rejection means the service worker is restarting; the next tick sends fresh state.
  ext.runtime.sendMessage({ kind: "reader-event", event } satisfies ReaderMessage).catch(() => {});
});
