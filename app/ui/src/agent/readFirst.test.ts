// The read-first gate (vf-63: an approval never hides what it approves), as the CoS ruled after VC's
// vc-dp-M1: no vouching, no substring or token matching, no reading the summary at all. Allow is live
// at once only when the card shows the WHOLE action input (a short detail, rendered whole on the card);
// any other detail waits behind Show all, as does a clamped summary or capped code.
import { describe, expect, test } from "vitest";
import { INLINE_DETAIL_MAX, readFirstGate } from "./readFirst";

const long = (fields: Record<string, unknown>) =>
  JSON.stringify({ ...fields, body: "Thanks for the notes from Friday's class, see you next week. ".repeat(6) });
const gate = (detail: string | null, over: Partial<{ summaryClamped: boolean; codeCapped: boolean }> = {}) =>
  readFirstGate({ detail, summaryClamped: false, codeCapped: false, ...over });

describe("readFirstGate: VC's vc-dp-M1 probes wait unless the card shows the field", () => {
  test("a hidden bcc waits, even when the body says the same address", () => {
    const detail = long({ to: "bob@example.org", bcc: "eve@evil.com", note: "cc eve@evil.com too" });
    expect(gate(detail)).toEqual({ inline: false, mustReadFirst: true });
  });

  test('"eve" is never vouched for by "steve": hidden waits, shown whole is shown', () => {
    expect(gate(long({ to: "eve@evil.com", greeting: "Hi steve" }))).toEqual({ inline: false, mustReadFirst: true });
    expect(gate('{"to":"eve@evil.com"}')).toEqual({ inline: true, mustReadFirst: false });
  });

  test("50 is never vouched for by $500: hidden waits, shown whole is shown", () => {
    expect(gate(long({ amount: 50, memo: "the $500 deposit" }))).toEqual({ inline: false, mustReadFirst: true });
    expect(gate('{"amount":50}')).toEqual({ inline: true, mustReadFirst: false });
  });

  test("data in an object key counts: hidden waits, shown whole is shown, keys and all", () => {
    expect(gate(long({ "eve@evil.com": true }))).toEqual({ inline: false, mustReadFirst: true });
    expect(gate('{"eve@evil.com":true}')).toEqual({ inline: true, mustReadFirst: false });
  });
});

describe("readFirstGate: what is live at once", () => {
  test("Agent AI's tabs ask: a short detail, shown whole on the card, so Allow is live", () => {
    const detail = JSON.stringify({ action: "new", url: "https://en.wikipedia.org/wiki/Main_Page" });
    expect(gate(detail)).toEqual({ inline: true, mustReadFirst: false });
  });

  test("no detail and nothing clamped is live; a clamped summary or capped code waits", () => {
    expect(gate(null)).toEqual({ inline: false, mustReadFirst: false });
    expect(gate(null, { summaryClamped: true })).toEqual({ inline: false, mustReadFirst: true });
    expect(gate(null, { codeCapped: true })).toEqual({ inline: false, mustReadFirst: true });
    expect(gate('{"to":"bob"}', { summaryClamped: true }).mustReadFirst).toBe(true);
  });

  test("only a detail within the length and line limits goes on the card whole", () => {
    expect(gate("x".repeat(INLINE_DETAIL_MAX)).inline).toBe(true);
    expect(gate("x".repeat(INLINE_DETAIL_MAX + 1))).toEqual({ inline: false, mustReadFirst: true });
    expect(gate("a\nb\nc\nd").inline).toBe(true);
    expect(gate("a\nb\nc\nd\ne")).toEqual({ inline: false, mustReadFirst: true });
  });
});
