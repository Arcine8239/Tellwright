// Content script for meet.google.com.
import { ext, type ReaderMessage } from "./chrome";
import { startReading } from "./content";
import { meet } from "./selectors/meet";

startReading(meet, (event) => {
  // A rejection means the service worker is restarting; the next tick sends fresh state.
  ext.runtime.sendMessage({ kind: "reader-event", event } satisfies ReaderMessage).catch(() => {});
});
