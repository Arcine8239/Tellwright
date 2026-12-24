// vc-hunt-M25: Windows High Contrast (forced colours) repaints every background and drops every
// box-shadow, so an on/off or selected state shown only by a background colour or a shadow vanishes.
// Each of these three places must also show its state without colour: a knob position plus a border
// in system colours for the settings switch, and a mark (an underline, a border or an outline) for
// a selected tab, in the design system and on the dashboard.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

const read = (path: string) =>
  readFileSync(resolve(__dirname, "..", path), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");

/** The bodies of every `@media (forced-colors: active)` block in a stylesheet, joined. */
function forcedColorsBlocks(css: string): string {
  const out: string[] = [];
  const re = /@media\s*\(\s*forced-colors\s*:\s*active\s*\)\s*\{/g;
  for (let m = re.exec(css); m; m = re.exec(css)) {
    let depth = 1;
    let i = m.index + m[0].length;
    const start = i;
    while (i < css.length && depth > 0) {
      if (css[i] === "{") depth++;
      else if (css[i] === "}") depth--;
      i++;
    }
    out.push(css.slice(start, i - 1));
  }
  return out.join("\n");
}

/** [selectors, body] for each rule in a block. */
function rules(block: string): [string[], string][] {
  return [...block.matchAll(/([^{}]+)\{([^{}]*)\}/g)].map((m) => [
    m[1].split(",").map((s) => s.trim().replace(/\s+/g, " ")),
    m[2],
  ]);
}

/** A state mark that is not a colour: an underline, or a border or outline with a width. */
const marksWithoutColour = (body: string) =>
  /text-decoration(-line)?\s*:[^;]*underline/.test(body) ||
  /(^|[;\s])(outline|border(-(top|bottom|left|right|block-end|block-start|inline-start|inline-end))?)\s*:\s*\d/.test(body);

const ruleFor = (block: string, selector: string) =>
  rules(block).find(([selectors]) => selectors.includes(selector))?.[1];

describe("states survive Windows High Contrast (vc-hunt-M25)", () => {
  it("the settings switch keeps its knob position and adds system-colour edges", () => {
    const src = readFileSync(resolve(__dirname, "../components/ui/Switch.tsx"), "utf8");
    // The knob still moves when on: a position, not a colour.
    expect(src).toContain("peer-checked:after:translate-x-full");
    // In forced colours the track has a border, the knob is painted, and on is told apart.
    for (const cls of [
      "forced-colors:border",
      "forced-colors:border-[ButtonText]",
      "forced-colors:after:bg-[ButtonText]",
      "forced-colors:peer-checked:bg-[Highlight]",
      "forced-colors:peer-checked:after:bg-[HighlightText]",
    ]) {
      expect(src.split(/\s|"/)).toContain(cls);
    }
  });

  it("the design system's selected tab shows a mark that is not a colour", () => {
    const block = forcedColorsBlocks(read("design/primitives.css"));
    for (const selector of ['.w-tab[aria-selected="true"]', '.w-tab[aria-current="page"]']) {
      const body = ruleFor(block, selector);
      expect(body, `${selector} has a forced-colours rule`).toBeDefined();
      expect(marksWithoutColour(body!), `${selector} is marked without colour`).toBe(true);
    }
  });

  it("the dashboard's selected tab shows a mark that is not a colour, on a selector that matches", () => {
    const block = forcedColorsBlocks(read("app/dashboard/dashboard.css"));
    // The dashboard's tabs are .w-tab buttons in .dash-tabs; no element has a .dash-tab class.
    expect(rules(block).flatMap(([s]) => s).filter((s) => /\.dash-tab(?![s\w-])/.test(s))).toEqual([]);
    const body = ruleFor(block, '.dash-tabs [role="tab"][aria-selected="true"]');
    expect(body).toBeDefined();
    expect(marksWithoutColour(body!)).toBe(true);
    // vc-dl-agent-M1: the segmented tabs are ringed, as the Agent page's are.
    expect(body).toMatch(/outline:\s*2px solid Highlight;/);
  });

  it("the grouped lists ring the picked tab and chat inside their own edge", () => {
    for (const [file, selector] of [
      ["agent/agent.css", '.agent-tabs .w-tab[aria-selected="true"]'],
      ["agent/chat/chat.css", '.cl-open[aria-current="true"]'],
    ]) {
      const body = ruleFor(forcedColorsBlocks(read(file)), selector);
      expect(body, `${selector} has a forced-colours rule`).toBeDefined();
      expect(body, selector).toMatch(/outline:\s*2px solid Highlight;/);
      expect(body, selector).toMatch(/outline-offset:\s*-2px;/);
    }
  });

  // vc-hunt-M25, the rest: the dashboard blocks' own switch, and the app's selected nav and list items.
  it("the blocks' switch (.wb-switch) has the design switch's forced-colours rules", () => {
    const design = forcedColorsBlocks(read("design/primitives.css"));
    const blocks = forcedColorsBlocks(read("blocks/blocks.css"));
    const norm = (body: string | undefined) => body?.replace(/\s+/g, " ").trim();
    // The blocks' knob is the switch's <span>, where the design switch's is its ::after.
    const pairs: [string, string][] = [
      [".w-switch", ".wb-switch"],
      [".w-switch::after", ".wb-switch > span"],
      ['.w-switch[aria-checked="true"]', '.wb-switch[aria-checked="true"]'],
      ['.w-switch[aria-checked="true"]::after', '.wb-switch[aria-checked="true"] > span'],
    ];
    for (const [from, to] of pairs) {
      expect(norm(ruleFor(design, from)), `${from} in the design system`).toBeDefined();
      expect(norm(ruleFor(blocks, to)), `${to} copies ${from}`).toBe(norm(ruleFor(design, from)));
    }
  });

  it("the app's selected nav and list items show a mark that is not a colour", () => {
    const block = forcedColorsBlocks(read("App.css"));
    for (const selector of [
      '.sidebar-item[aria-current="page"]',
    ]) {
      const body = ruleFor(block, selector);
      expect(body, `${selector} has a forced-colours rule`).toBeDefined();
      expect(marksWithoutColour(body!), `${selector} is marked without colour`).toBe(true);
      // A border or outline is drawn in a system colour, which forced colours keep.
      if (/(border|outline)\s*:/.test(body!)) {
        expect(body, `${selector} uses a system colour`).toMatch(/\b(Highlight|CanvasText|ButtonText)\b/);
      }
    }
  });

  it("those selectors match the elements that carry the state", () => {
    const src = (path: string) => readFileSync(resolve(__dirname, "..", path), "utf8");
    // The sidebar's page button: background and shadow only, so it needs a class to hang the rule on.
    const sidebar = src("components/Sidebar.tsx");
    expect(sidebar).toContain('aria-current={isActive ? "page" : undefined}');
    expect(sidebar.split(/\s|"|`/)).toContain("sidebar-item");
  });
});
