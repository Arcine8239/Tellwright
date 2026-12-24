// t6-26 G12 (HIGH): a BrowserOS click, fill, select, type or act approval names what it acts on: the
// element's role and name, the page, and whether it is risky (Send, Delete, Buy...). Before this the
// user saw only an opaque ref ("e264") and couldn't tell Compose from Send.
import { describe, expect, test } from "vitest";
import { readTarget } from "./target";

const row = (extra: Record<string, unknown>, tool = "mcp__browseros__click") => ({
  id: "toolu_1",
  job: "j",
  tool,
  summary: "Click e264",
  created_at: "2026-11-30T15:00:00Z",
  stale: false,
  ...extra,
});
const GMAIL = { title: "Gmail – Inbox", url: "https://mail.google.com/mail/u/0/#inbox" };

describe("readTarget", () => {
  test("a request without target fields has none", () => {
    expect(readTarget(row({}))).toBeNull();
    expect(readTarget(row({ element: null, page: null }))).toBeNull();
  });

  test("a named element, its page's title and host, and risky", () => {
    expect(readTarget(row({ element: { role: "button", name: "Send" }, page: GMAIL, risky: true }))).toEqual({
      verb: "click",
      element: { kind: "named", name: "Send", role: "button" },
      page: { title: "Gmail – Inbox", host: "mail.google.com" },
      risky: true,
      hadControls: false,
    });
  });

  test("the verb follows the tool, bare or mcp__", () => {
    const verb = (tool: string) => readTarget(row({ element: { role: "textbox", name: "To" }, page: GMAIL }, tool))?.verb;
    expect(verb("mcp__browseros__fill")).toBe("fill");
    expect(verb("type")).toBe("type");
    expect(verb("mcp__browseros__select_option")).toBe("select");
    expect(verb("mcp__browseros__select")).toBe("select");
    expect(verb("mcp__browseros__act")).toBe("act");
    expect(verb("mcp__browseros__hover")).toBe("act");
  });

  test("Agent AI's shape: element null with element_unknown true is an element Tellwright couldn't identify", () => {
    expect(readTarget(row({ element: null, element_unknown: true, page: GMAIL, risky: false }))?.element).toEqual({
      kind: "unknown",
    });
    expect(readTarget(row({ element: null, element_unknown: true, page: null, risky: false }))).not.toBeNull();
  });

  test("a non-browser request carrying the fields empty has no target", () => {
    expect(
      readTarget(row({ element: null, element_unknown: false, page: null, risky: false }, "mcp__whisper__write_note")),
    ).toBeNull();
  });

  test("act takes its verb from its action input's kind (RequestRow.detail)", () => {
    const verb = (detail: unknown) =>
      readTarget(row({ element: { role: "button", name: "Send", label: null }, page: GMAIL, detail }, "mcp__browseros__act"))
        ?.verb;
    expect(verb('{"kind":"click","ref":"e264"}')).toBe("click");
    expect(verb('{"kind":"fill","ref":"e12","text":"hi"}')).toBe("fill");
    expect(verb('{"kind":"type","ref":"e12","text":"hi"}')).toBe("type");
    expect(verb('{"kind":"select","ref":"e3","value":"Work"}')).toBe("select");
    expect(verb('{"kind":"hover","ref":"e3"}')).toBe("act");
    expect(verb("not json")).toBe("act");
    expect(verb(null)).toBe("act");
    expect(verb('{"kind":5}')).toBe("act");
  });

  test("an escaped detail that isn't strict JSON still gives its kind (Agent AI)", () => {
    const verb = (detail: string) =>
      readTarget(row({ element: { role: "button", name: "Send", label: null }, detail }, "mcp__browseros__act"))?.verb;
    expect(verb('{"kind":"click","ref":"e264","note":"cut \\x01 here}')).toBe("click");
    expect(verb('{"ref":"e264","kind":"hover"')).toBe("act");
  });

  test("the kind is read only for act; a click tool stays a click", () => {
    expect(
      readTarget(row({ element: { role: "button", name: "Send" }, detail: '{"kind":"fill"}' }, "mcp__browseros__click"))?.verb,
    ).toBe("click");
  });

  test("an element Tellwright couldn't identify", () => {
    expect(readTarget(row({ element: "unknown", page: GMAIL }))?.element).toEqual({ kind: "unknown" });
    expect(readTarget(row({ element: { role: "", name: "" }, page: GMAIL }))?.element).toEqual({ kind: "unknown" });
  });

  test("no name: the label stands in, and with neither the element is unnamed", () => {
    expect(readTarget(row({ element: { role: "button", name: "", label: "Close" } }))?.element).toEqual({
      kind: "named",
      name: "Close",
      role: "button",
    });
    expect(readTarget(row({ element: { role: "link", name: "  ", label: null } }))?.element).toEqual({
      kind: "unnamed",
      role: "link",
    });
  });

  test("risky only when it says true", () => {
    expect(readTarget(row({ element: { role: "button", name: "Send" }, risky: "yes" }))?.risky).toBe(false);
    expect(readTarget(row({ element: { role: "button", name: "Send" } }))?.risky).toBe(false);
  });

  test("an unknown element is always risky, like the sidecar's fail-safe (chief of staff's G12 ruling)", () => {
    // It could be Send or Delete; the UI must not look calmer than the backend.
    expect(readTarget(row({ element: null, element_unknown: true, page: GMAIL, risky: true }))).toMatchObject({
      element: { kind: "unknown" },
      risky: true,
    });
    expect(readTarget(row({ element: null, element_unknown: true, page: GMAIL, risky: false }))?.risky).toBe(true);
    expect(readTarget(row({ element: "unknown" }))?.risky).toBe(true);
  });

  test("hidden characters a page planted in a name or title are removed and flagged", () => {
    const t = readTarget(
      row({ element: { role: "button", name: "Se\u202End\u200B" }, page: { title: "Inbox\u2066", url: "https://mail.google.com/" } }),
    );
    expect(t?.element).toEqual({ kind: "named", name: "Send", role: "button" });
    expect(t?.page?.title).toBe("Inbox");
    expect(t?.hadControls).toBe(true);
  });

  test("a page with no usable URL keeps what it has; no page is null", () => {
    expect(readTarget(row({ element: { role: "button", name: "OK" }, page: { title: "", url: "not a url" } }))?.page).toEqual({
      title: "",
      host: "not a url",
    });
    expect(readTarget(row({ element: { role: "button", name: "OK" } }))?.page).toBeNull();
  });
});
