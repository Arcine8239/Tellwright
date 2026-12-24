// @vitest-environment happy-dom
// The approval's sentence (agent.requests.target): what it says, as the user reads it.
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, test } from "vitest";
import "@/i18n";
import { ScriptLine } from "./RequestScript";
import { TargetLine } from "./RequestTarget";
import { readScript, readTarget } from "./target";

const GMAIL = { title: "Gmail – Inbox", url: "https://mail.google.com/mail/u/0/#inbox" };

const render = (node: React.ReactElement) => {
  const el = document.createElement("div");
  el.innerHTML = renderToStaticMarkup(node);
  return el;
};
const sentence = (el: Element) => el.querySelector(".agent-target")?.textContent ?? "";
const targetLine = (row: Record<string, unknown>) => render(<TargetLine target={readTarget(row)!} />);

// vc-t6-26fe-L4: execute_action, upload, download and the like name no element at all. The line said
// "an element Whisper couldn't identify" and told the user to check the page for it.
describe("vc-t6-26fe-L4: a request that names no element", () => {
  const upload = { tool: "mcp__browseros__upload", element: null, element_unknown: false, risky: true };

  test("says what it acts on, and never that Tellwright couldn't identify an element", () => {
    const el = targetLine({ ...upload, page: GMAIL });
    expect(sentence(el)).toBe("Act on mail.google.com (Gmail – Inbox)");
    expect(el.textContent).not.toContain("identify");
    expect(el.querySelector(".agent-request__hint")).toBeNull();
  });

  test("with no page either, there is no sentence: the card's summary says it", () => {
    expect(targetLine({ ...upload, page: null }).innerHTML).toBe("");
  });

  test("an element Tellwright could not identify still says so", () => {
    const el = targetLine({ tool: "click", element: null, element_unknown: true, page: GMAIL, risky: true });
    expect(sentence(el)).toBe("Click an element Tellwright couldn’t identify on mail.google.com (Gmail – Inbox)");
    expect(el.querySelector(".agent-request__hint")).not.toBeNull();
  });
});

// vc-t6-26fe-L2: the page title is whatever the page says it is, and it came before the real host.
describe("vc-t6-26fe-L2: the real host comes before the page's own title", () => {
  const click = (page: unknown) => ({ tool: "click", element: { role: "button", name: "Send" }, page });

  test("on an element approval", () => {
    const el = targetLine(click({ title: "mybank.com", url: "https://evil.example/x" }));
    expect(sentence(el)).toBe("Click ‘Send’ (button) on evil.example (mybank.com)");
  });

  test("on a script approval", () => {
    const script = readScript({ tool: "evaluate_script", code: "x()", page: GMAIL })!;
    expect(sentence(render(<ScriptLine script={script} />))).toBe(
      "Run a script on this page: mail.google.com (Gmail – Inbox)",
    );
  });

  test("a page with no title is its host; with no address, its title", () => {
    expect(sentence(targetLine(click({ title: "", url: "https://evil.example/" })))).toBe(
      "Click ‘Send’ (button) on evil.example",
    );
    expect(sentence(targetLine(click({ title: "Inbox", url: "" })))).toBe("Click ‘Send’ (button) on Inbox");
  });

  test("a title is shown as text, never as markup", () => {
    const el = targetLine(click({ title: "<b>x</b>", url: "https://evil.example/" }));
    expect(sentence(el)).toBe("Click ‘Send’ (button) on evil.example (<b>x</b>)");
    expect(el.querySelector(".agent-target b")).toBeNull();
  });
});
