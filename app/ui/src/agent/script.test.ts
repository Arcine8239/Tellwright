// t6-27 G15: a page-script approval (BrowserOS evaluate, evaluate_script, run) says "Run a script on this
// page", in red, and shows the code itself, never "an element Whisper couldn't identify". Agent AI's
// RequestRow: action "script", code (escaped, capped at 4,000 characters; the whole input stays in detail).
import { describe, expect, test } from "vitest";
import { readScript, readTarget } from "./target";

const GMAIL = { title: "Gmail – Inbox", url: "https://mail.google.com/mail/u/0/#inbox" };
const row = (extra: Record<string, unknown>, tool = "mcp__browseros__evaluate_script") => ({
  id: "toolu_1",
  job: "j",
  tool,
  summary: "Risky, this could send, pay or delete: Run a script on mail.google.com: ...",
  created_at: "2026-11-30T15:00:00Z",
  stale: false,
  ...extra,
});

describe("readScript", () => {
  test("a script request gives its code and page, from Agent AI's action and code fields", () => {
    expect(
      readScript(
        row({ action: "script", code: "document.querySelector('#send').click()", page: GMAIL, element: null, element_unknown: false, risky: true }),
      ),
    ).toEqual({
      code: "document.querySelector('#send').click()",
      page: { title: "Gmail – Inbox", host: "mail.google.com" },
      hadControls: false,
      capped: false,
      everyTab: false,
    });
  });

  test("action script marks a script whatever the tool", () => {
    expect(readScript(row({ action: "script", code: "x()" }, "mcp__browseros__act"))?.code).toBe("x()");
  });

  test("without a code field the code comes from the action input (detail)", () => {
    const code = (detail: string, tool?: string) => readScript(row({ detail }, tool))?.code;
    expect(code('{"page":1,"expression":"document.title"}')).toBe("document.title");
    expect(code('{"page":1,"script":"return 1"}', "mcp__browseros__run")).toBe("return 1");
    expect(code('{"function":"() => location.href"}', "mcp__browseros__evaluate")).toBe("() => location.href");
    expect(code('{"code":"alert(1)"}', "run")).toBe("alert(1)");
  });

  test("a script whose code wasn't sent still counts as a script, with no code", () => {
    expect(readScript(row({ action: "script", code: null, detail: "not json" }))).toEqual({
      code: "",
      page: null,
      hadControls: false,
      capped: false,
      everyTab: false,
    });
  });

  test("code at the 4,000-character cap is marked capped", () => {
    expect(readScript(row({ action: "script", code: "a".repeat(4000) }))?.capped).toBe(true);
    expect(readScript(row({ action: "script", code: "a".repeat(3999) }))?.capped).toBe(false);
  });

  test("other actions are not scripts", () => {
    expect(readScript(row({ action: null, element: { role: "button", name: "Send" } }, "mcp__browseros__click"))).toBeNull();
    expect(readScript(row({ action: null, code: null }, "mcp__whisper__write_note"))).toBeNull();
  });

  test("only evaluate, evaluate_script and run are script tools (Agent AI's list)", () => {
    for (const tool of ["mcp__browseros__run_script", "mcp__browseros__execute_script", "mcp__browseros__execute_action"])
      expect(readScript(row({ action: null, detail: '{"code":"x()"}' }, tool)), tool).toBeNull();
  });

  test("hidden characters in the code are removed and flagged", () => {
    expect(readScript(row({ action: "script", code: "send\u202E()" }))).toMatchObject({ code: "send()", hadControls: true });
  });
});

describe("a script request never reads as an element", () => {
  test("readTarget gives nothing for it", () => {
    expect(readTarget(row({ action: "script", code: "x()", element: null, element_unknown: false, page: GMAIL, risky: true }))).toBeNull();
    expect(readTarget(row({ element: null, element_unknown: true, page: GMAIL }))).toBeNull();
  });
});
