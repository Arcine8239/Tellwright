// t10 W7: the Words screen's logic. The core's own checks (64 characters, 4 words, tidied
// whitespace) are mirrored so the form can say what's wrong before sending.
import { describe, expect, test } from "vitest";
import { checkForm, inView, parseHeard, tidy, type WordRow } from "./lexicon";

const row = (over: Partial<WordRow>): WordRow => ({
  id: 1,
  text: "Oriven",
  heard: [],
  pending: [],
  off: [],
  kind: "replacement",
  source: "manual",
  state: "active",
  pinned: false,
  hits: 0,
  created: "2026-11-30T10:00:00Z",
  last_used: null,
  ...over,
});

describe("tidy", () => {
  test("trims and closes up runs of whitespace", () => {
    expect(tidy("  sherpa   onnx \n")).toBe("sherpa onnx");
  });
});

describe("parseHeard", () => {
  test("splits on commas, tidies and drops blanks and repeats (any case)", () => {
    expect(parseHeard(" Orivan,  o  rivin ,, orivan ")).toEqual(["Orivan", "o rivin"]);
  });
  test("an empty field is no heard forms", () => {
    expect(parseHeard("   ")).toEqual([]);
  });
});

describe("checkForm", () => {
  test("a spelling is needed", () => {
    expect(checkForm("  ", "")).toEqual({ text: "empty" });
  });
  test("at most 64 characters and 4 words, for the spelling and each heard form", () => {
    expect(checkForm("a".repeat(65), "")).toEqual({ text: "long" });
    expect(checkForm("one two three four five", "")).toEqual({ text: "words" });
    expect(checkForm("Tauri", "tory, one two three four five")).toEqual({ heard: "words" });
    expect(checkForm("Tauri", `tory, ${"b".repeat(65)}`)).toEqual({ heard: "long" });
  });
  test("a heard form that is the spelling itself is refused", () => {
    expect(checkForm("Tauri", "tauri")).toEqual({ heard: "same" });
  });
  // vc-hunt-L24 (the core's rule, shown before the call): the transcript's words are compared
  // without punctuation at their edges or a final 's, so such a heard form would never match.
  test("a new heard form with punctuation at a word's start or end, or ending in 's, is refused", () => {
    for (const bad of ["Tori.", "Tori's", "Tori’s", "C++", "Mr. Smith", "(Tori)"]) {
      expect(checkForm("Tauri", `tory, ${bad}`), bad).toEqual({ heard: "edge" });
    }
  });
  test("punctuation inside a word is fine, and so is a form the word already had", () => {
    expect(checkForm("Tauri", "sherpa-onnx, Tor-ai, O'Tori")).toEqual({});
    expect(checkForm("C++", "see plus plus")).toEqual({});
    // Stored before the rule: the core keeps it, so an edit may send it back.
    expect(checkForm("Tauri", "Torai., Tori", ["Torai."])).toEqual({});
  });
  test("a good form has no problems", () => {
    expect(checkForm("Whisper Flow", "wisper flow, whisper flo")).toEqual({});
  });
});

describe("inView", () => {
  const words = [
    row({ id: 1, text: "Tauri", state: "active" }),
    row({ id: 2, text: "Gemma", state: "suggested" }),
    row({ id: 3, text: "Oriven", state: "active", pending: ["Orivan"] }),
    row({ id: 4, text: "ok", state: "removed" }),
  ];
  const ids = (v: Parameters<typeof inView>[1], q = "") => inView(words, v, q).map((w) => w.id);

  test("in use: active words; waiting: suggested words and words with heard forms awaiting Keep", () => {
    expect(ids("active")).toEqual([1, 3]);
    expect(ids("waiting")).toEqual([2, 3]);
    expect(ids("removed")).toEqual([4]);
  });
  test("the search matches the spelling or any heard form, any case", () => {
    expect(ids("active", "orivan")).toEqual([3]);
    expect(ids("active", "TAU")).toEqual([1]);
  });
  // Decision 168: paused wins over waiting, so a paused form isn't to review.
  test("an active word whose only waiting form is paused is not to review", () => {
    const w = row({ heard: ["affect"], pending: ["affect"], off: ["affect"] });
    expect(inView([w], "waiting", "")).toEqual([]);
    expect(inView([w], "active", "")).toEqual([w]);
  });
});
