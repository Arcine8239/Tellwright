// t10 W5: the overlay's "Learned" notices (Dict Backend 0ae48e9). The core sends one Learned per word
// a draft fix taught, after Inserted, and keeps the overlay up for them; Hide or a new Show ends them.
import { expect, test } from "vitest";
import { initialState, overlayReducer, type OverlayAction, type OverlayState } from "./reducer";

const run = (...events: unknown[]): OverlayState =>
  events.reduce<OverlayState>((s, e) => overlayReducer(s, e as OverlayAction), initialState);

const SHOW = { type: "Show", placement: "centered" };
const learned = (over: Record<string, unknown> = {}) => ({
  type: "Learned",
  id: 7,
  text: "Oriven",
  heard: "Orivan",
  active: false,
  ask_after_paste: false,
  ...over,
});

test("a Learned after the insert shows the notice", () => {
  const s = run(SHOW, { type: "Inserted", via: "pasted" }, learned());
  expect(s.view).toBe("learned");
  expect(s.learned).toEqual([{ id: 7, text: "Oriven", heard: "Orivan", active: false, ask: false }]);
});

test("each word taught is its own notice, in order", () => {
  const s = run(SHOW, learned(), learned({ id: 8, text: "Tauri", heard: "Tori", active: true }));
  expect(s.learned.map((l) => [l.text, l.active])).toEqual([
    ["Oriven", false],
    ["Tauri", true],
  ]);
});

test("the after-paste question rides on the notice that asks it", () => {
  expect(run(SHOW, learned({ ask_after_paste: true })).learned[0].ask).toBe(true);
});

test("Hide and a new dictation end the notices", () => {
  expect(run(SHOW, learned(), { type: "Hide" }).learned).toEqual([]);
  const s = run(SHOW, learned(), SHOW);
  expect(s.learned).toEqual([]);
  expect(s.view).toBe("dictation");
});

test("a Learned with no overlay up, or a malformed one, changes nothing", () => {
  expect(run(learned())).toEqual(initialState);
  expect(run(SHOW, learned({ text: 3 })).learned).toEqual([]);
  expect(run(SHOW, learned({ id: "x" })).learned).toEqual([]);
});

// vb-hunt-d-M3: a clipboard fallback that also taught a word showed only "Learned X", so the user was
// never told the text still needed Ctrl+V. What the insert left to do is kept next to the notices.
test("a clipboard insert that taught a word keeps the paste note under the notice (vb-hunt-d-M3)", () => {
  const s = run(SHOW, { type: "Inserted", via: "clipboard" }, learned());
  expect(s.view).toBe("learned");
  expect(s.pasteNote).toBe("copied");
});

test("a part-typed insert that taught a word keeps its note too (vb-hunt-d-M3)", () => {
  expect(run(SHOW, { type: "Inserted", via: "partly_typed" }, learned()).pasteNote).toBe("partlyTyped");
});

test("an insert that went in whole leaves no paste note, and a new dictation clears it (vb-hunt-d-M3)", () => {
  expect(run(SHOW, { type: "Inserted", via: "pasted" }, learned()).pasteNote).toBeNull();
  expect(run(SHOW, { type: "Inserted", via: "clipboard" }, learned(), SHOW).pasteNote).toBeNull();
  expect(run(SHOW, { type: "Inserted", via: "clipboard" }, { type: "Hide" }).pasteNote).toBeNull();
});
