// t6-26 G9: finding the user's Dashboard blocks by their words ("my photosynthesis flashcards" was a
// table on the Notes tab, and the agent only looked at note files). Reading only: the core's
// list_tabs and get_tab, searched here.

export type TabBlocks = { id: number; name: string; blocks: { id: number; block_type: string; fields?: unknown }[] };
export type Match = { tab: string; tab_id: number; block_id: number; block_type: string; title?: string; snippet: string };

const MAX_MATCHES = 20;
const SNIPPET = 160;

// Every string in a block's fields, in order.
function words(v: unknown, out: string[] = []): string[] {
  if (typeof v === "string") out.push(v);
  else if (typeof v === "number") out.push(String(v));
  else if (Array.isArray(v)) v.forEach((x) => words(x, out));
  else if (v && typeof v === "object") Object.values(v).forEach((x) => words(x, out));
  return out;
}

const titleOf = (fields: unknown) => {
  const f = fields as { title?: unknown; label?: unknown } | undefined;
  const t = typeof f?.title === "string" ? f.title : typeof f?.label === "string" ? f.label : undefined;
  return t?.slice(0, SNIPPET);
};

/**
 * The blocks whose words contain every word of `query` (any case), newest tab order kept, with a
 * snippet around the first word found. An empty query lists every block.
 */
export function searchBlocks(tabs: TabBlocks[], query: string): { matches: Match[]; more: number } {
  const want = query.toLowerCase().split(/\s+/).filter(Boolean);
  const matches: Match[] = [];
  let more = 0;
  for (const tab of tabs) {
    for (const b of tab.blocks) {
      const text = words(b.fields).join(" | ");
      const lower = text.toLowerCase();
      if (!want.every((w) => lower.includes(w))) continue;
      if (matches.length >= MAX_MATCHES) {
        more++;
        continue;
      }
      const at = want.length ? Math.max(0, lower.indexOf(want[0]) - 40) : 0;
      matches.push({
        tab: tab.name,
        tab_id: tab.id,
        block_id: b.id,
        block_type: b.block_type,
        ...(titleOf(b.fields) ? { title: titleOf(b.fields) } : {}),
        snippet: text.slice(at, at + SNIPPET),
      });
    }
  }
  return { matches, more };
}
