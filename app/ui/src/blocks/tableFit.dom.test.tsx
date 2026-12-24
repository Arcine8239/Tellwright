// @vitest-environment happy-dom
// Who gives way in a table that is tight for room, and how it says there is more to scroll to.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../i18n/locales/en/translation.json";
import { Block } from "./Block";
import { DATE_SENTENCE, DATES } from "./gallery/samples";
import { breakPieces, columnFits, keepsWhole } from "./logic";

describe("columnFits", () => {
  const col = (...texts: string[]) => ({ texts });
  const LONG = "Ask the van service to bring the raised beds and both ladders to the garden";
  it("keeps dates, times and amounts whole and lets the wordy column give way", () => {
    expect(columnFits([col(LONG, "Compost"), col("Thu 8:30 am"), col("$1,146.50"), col("yes", "")])).toEqual(["long", "tight", "tight", "tight"]);
  });
  it("a middling column asks for its own width before the long one gets more than its least", () => {
    expect(columnFits([col(LONG), col("Thursday the 11th, after lunch")])).toEqual(["long", 24]);
  });
  it("a date with a time stays whole in any script, and its column with it", () => {
    for (const date of [...DATES, "Wednesday 10 Dec, 8:30 am", "٨:٣٠ الخميس", "목요일 오전 8시"]) {
      expect(keepsWhole(date), date).toBe(true);
      expect(columnFits([col(LONG), col(date, "")]), date).toEqual(["long", "tight"]);
    }
  });
  it("a sentence with a date in it still wraps, and so does a longer text without a time", () => {
    for (const s of [DATE_SENTENCE, "Ask for the van at 8:30 on Thu", "Thursday the 11th, after lunch"]) expect(keepsWhole(s), s).toBe(false);
  });
  it("two wordy columns share, a column of signs or bars never counts as words, and nothing at all is fine", () => {
    expect(columnFits([col(LONG), col(LONG.slice(0, 60)), { texts: [LONG], mark: true }])).toEqual(["long", "long", "tight"]);
    expect(columnFits([col(), col("")])).toEqual(["tight", "tight"]);
  });
});

describe("breakPieces", () => {
  it("parts a long address after its slashes and dots, and gives the text back whole", () => {
    const url = "https://bookings.garden.example/deliveries/2026/order-07?draft=true";
    expect(breakPieces(url)).toEqual(["https://", "bookings.", "garden.", "example/", "deliveries/", "2026/", "order-07?", "draft=", "true"]);
    expect(breakPieces(`See ${url} today`).join("")).toBe(`See ${url} today`);
  });
  it("parts nothing else: not a word, however long, and not between words, where a break would undo a line kept whole", () => {
    for (const s of ["10:30 am", "Pebble 14", "Pneumonoultramicroscopicsilicovolcanoconiosis and/or tea"]) expect(breakPieces(s)).toEqual([s]);
    expect(breakPieces("See https://bookings.garden.example/a now, please")).toEqual(["See https://", "bookings.", "garden.", "example/", "a now, please"]);
    expect(breakPieces("")).toEqual([]);
  });
});

describe("a table wider than its card", () => {
  let el: HTMLElement;
  let root: Root;
  let wide = 0;
  beforeAll(async () => {
    (globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;
    await i18n.use(initReactI18next).init({ lng: "en", resources: { en: { translation: en } }, interpolation: { escapeValue: false } });
  });
  beforeEach(() => {
    vi.spyOn(HTMLElement.prototype, "scrollWidth", "get").mockImplementation(() => wide);
    vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockImplementation(() => 300);
    el = document.body.appendChild(document.createElement("div"));
    root = createRoot(el);
  });
  afterEach(() => {
    act(() => root.unmount());
    el.remove();
    vi.restoreAllMocks();
  });
  const show = () => {
    const actions = { sendJob: vi.fn(), openUrl: vi.fn(), copyText: vi.fn(), revealFile: vi.fn() };
    act(() => root.render(<Block type="notes_table" fields={{ title: "Jobs", columns: ["What", "When"], rows: [["Compost", "Thu"]] }} variant="app" actions={actions} onChange={() => {}} />));
    return el.querySelector<HTMLElement>(".wb-table-wrap")!;
  };
  const fades = (e: HTMLElement) => [e.style.getPropertyValue("--wb-fade-left"), e.style.getPropertyValue("--wb-fade-right")];

  it("fades at the side with more, less as the end comes near, and is a named stop for the keyboard", () => {
    wide = 500;
    const box = show();
    expect([box.tabIndex, box.getAttribute("role"), box.getAttribute("aria-label")]).toEqual([0, "region", "Jobs"]);
    expect(fades(box)).toEqual(["0px", "56px"]);
    const to = (x: number) => act(() => ((box.scrollLeft = x), void box.dispatchEvent(new Event("scroll"))));
    to(180);
    expect(fades(box)).toEqual(["56px", "20px"]);
    to(200);
    expect(fades(box)).toEqual(["56px", "0px"]);
  });
  it("that fits has no fade and is no extra stop", () => {
    wide = 300;
    const box = show();
    expect(fades(box)).toEqual(["0px", "0px"]);
    expect(box.classList.contains("is-scrolling")).toBe(false);
    expect(box.hasAttribute("tabindex")).toBe(false);
  });
});
