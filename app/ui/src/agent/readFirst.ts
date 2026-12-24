/** The longest action input shown on the card itself, whole, rather than behind Show all. */
export const INLINE_DETAIL_MAX = 200;
const INLINE_DETAIL_LINES = 4;

/**
 * The read-first gate (vf-63: an approval never hides what it approves), as the CoS ruled after VC's
 * vc-dp-M1. Nothing on the card vouches for the action input: no summary, no substring or token
 * matching. Allow is live at once only when the card shows the whole input: a short detail, rendered
 * on the card whole (every key and value). A longer detail, a clamped summary or capped code waits for
 * Show all.
 */
export function readFirstGate({
  detail,
  summaryClamped,
  codeCapped,
}: {
  /** RequestRow.detail as shown (cleaned of hidden characters), or null when the row has none. */
  detail: string | null;
  summaryClamped: boolean;
  codeCapped: boolean;
}): { inline: boolean; mustReadFirst: boolean } {
  const inline = detail !== null && detail.length <= INLINE_DETAIL_MAX && detail.split("\n").length <= INLINE_DETAIL_LINES;
  return { inline, mustReadFirst: summaryClamped || codeCapped || (detail !== null && !inline) };
}
