import { describe, expect, it } from "vitest";
import { patchUpdater, replaceUpdater, type Fields } from "./edits";
import { toggleAt, timerToggle } from "./logic";

type Item = { text: string; done: boolean };
const items = (f: Fields) => f.items as Item[];
const base: Fields = {
  title: "Shopping",
  items: [
    { text: "Milk", done: false },
    { text: "Eggs", done: false },
  ],
};

describe("edits apply to the latest fields (CR1)", () => {
  it("two quick edits made from the same render are both kept", () => {
    // Both clicks happen before the host echoes the first save.
    const first = patchUpdater("checklist", (l) => ({ items: toggleAt(items(l), 0, "done") }));
    const second = patchUpdater("checklist", (l) => ({ items: toggleAt(items(l), 1, "done") }));
    const out = second(first(base));
    expect(items(out).map((i) => i.done)).toEqual([true, true]);
  });

  it("an agent append landing between render and click survives the user's edit", () => {
    const tick = patchUpdater("checklist", (l) => ({ items: toggleAt(items(l), 0, "done") }));
    const afterAgent = { ...base, items: [...items(base), { text: "Bread", done: false }] };
    const out = tick(afterAgent);
    expect(items(out).map((i) => i.text)).toEqual(["Milk", "Eggs", "Bread"]);
    expect(items(out)[0].done).toBe(true);
  });

  it("a plain patch keeps every field it does not name", () => {
    const out = patchUpdater("checklist", { hide_done: true })(base);
    expect(out.title).toBe("Shopping");
    expect(items(out)).toHaveLength(2);
  });

  it("an edit that would break the schema leaves the fields unchanged", () => {
    const tooMany = patchUpdater("checklist", (l) => ({
      items: [...items(l), ...Array.from({ length: 300 }, () => ({ text: "x", done: false }))],
    }));
    expect(tooMany(base)).toBe(base);
  });

  it("a replacement removes keys it leaves out, against the latest fields", () => {
    const running = { label: "Tea", seconds: 600, started_at: "2026-11-29T08:00:00.000Z" };
    const pause = replaceUpdater("timer", (l: Fields) => timerToggle(l as typeof running, Date.parse("2026-11-29T08:01:00.000Z")));
    const out = pause(running);
    expect(out.started_at).toBeUndefined();
    expect(out.paused_remaining).toBe(540);
    expect(out.label).toBe("Tea");
  });
});
