import type { Platform } from "../events";

// One selector table per platform (meet.ts, zoom.ts). Every field is a list of CSS selectors,
// tried in order; the first that matches wins. Put aria/role/data-* selectors first and class
// names last, so a page change usually means adding one line here.
// In a `name`, `text` or `avatar` list: "" means the item's own text, and "@attr" means the
// item's attribute `attr`.
export interface SelectorTable {
  platform: Platform;
  /** When one matches, this frame stays silent: the call runs in an inner frame that reports. */
  deferTo?: string[];
  /** Present only once the user is in the call (not the lobby or the "you left" page). */
  inCall: string[];
  /** `avatar` (an img inside the item) lets captions without a name be named by their avatar. */
  participant: { item: string[]; name: string[]; avatar?: string[] };
  /** Whoever is speaking now. With `within`, `item` is an indicator inside the speaker's tile. */
  speaking: { item: string[]; name: string[]; within?: string };
  caption: { region: string[]; block: string[]; name: string[]; text: string[]; avatar?: string[] };
}
