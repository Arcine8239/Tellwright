// @vitest-environment happy-dom
// d233: a script card names its site. With no page it says so: a browser-wide script (BrowserOS's "run")
// can act on any tab, and any other script's site may be unknown.
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, test } from "vitest";
import "@/i18n";
import { ScriptLine } from "./RequestScript";
import { readScript, showsSummary, STEP_TITLE_MAX } from "./target";

const render = (row: Record<string, unknown>) => {
  const el = document.createElement("div");
  el.innerHTML = renderToStaticMarkup(<ScriptLine script={readScript(row)!} />);
  return el.textContent ?? "";
};

describe("d233: the script card's site", () => {
  const row = { action: "script", code: "x()", page: null };

  test("a browser-wide script says it can act on any tab or site", () => {
    const shown = render({ ...row, tool: "mcp__browseros__run" });
    expect(shown).toContain("It can act on any tab or site and on the browser itself, not just one page.");
  });
  test("another script with no page says the site is unknown", () => {
    const shown = render({ ...row, tool: "mcp__browseros__evaluate" });
    expect(shown).toContain("Tellwright couldn’t tell which site this script runs on.");
    expect(shown).not.toContain("any tab or site");
  });
  test("with a page, neither", () => {
    const shown = render({ ...row, tool: "mcp__browseros__evaluate", page: { title: "Inbox", url: "https://mail.example.com/" } });
    expect(shown).toContain("mail.example.com");
    expect(shown).not.toContain("couldn’t tell");
    expect(shown).not.toContain("any tab or site");
  });
});

// The step's title is cut at 300 characters (the core's MAX_TITLE), so a longer line, such as an upload's
// full path, is shown on the card as well.
describe("d233: a line the step's title would cut", () => {
  test("is shown on the card", () => {
    expect(showsSummary({ code: false, inStep: true, length: STEP_TITLE_MAX + 1 })).toBe(true);
  });
  test("a shorter one is said once, at the step", () => {
    expect(showsSummary({ code: false, inStep: true, length: STEP_TITLE_MAX })).toBe(false);
    expect(showsSummary({ code: false, inStep: false, length: 10 })).toBe(true);
    expect(showsSummary({ code: true, inStep: false, length: STEP_TITLE_MAX + 1 })).toBe(false);
  });
});
