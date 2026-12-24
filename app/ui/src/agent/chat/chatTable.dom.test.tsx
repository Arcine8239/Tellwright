// @vitest-environment happy-dom
// chat-4: the table in an agent answer. Sortable on the same sorter and aria-sort as the dashboard's
// table, Copy as tab-separated text in the order shown (all rows, one click, nothing kept), and Save
// buttons only when the page that hosts it can save. The words under it say what the sort did.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "../../i18n/locales/en/translation.json";
import { ChatTable } from "./ChatTable";
import { parseAnswer, type PipeTable } from "./pipeTable";

beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({
    resources: { en: { translation: en } },
    lng: "en",
    interpolation: { escapeValue: false },
    react: { useSuspense: false },
  });
});

let root: Root;
let el: HTMLDivElement;
beforeEach(() => {
  vi.useFakeTimers();
  el = document.createElement("div");
  document.body.append(el);
  root = createRoot(el);
});
afterEach(() => {
  act(() => root.unmount());
  el.remove();
  vi.useRealTimers();
});

const table = (md: string): PipeTable => {
  const seg = parseAnswer(md).find((s) => s.kind === "table");
  if (!seg || seg.kind !== "table") throw new Error("no table in the fixture");
  return seg.table;
};

const LAPTOPS = table(
  [
    "| Laptop | Price | Battery |",
    "| --- | --- | --- |",
    "| Zen 13 | $1,150 | 14 h |",
    "| Aero 14 | $999 | 11 h |",
    "| Book 15 | $85 | |",
  ].join("\n"),
);

type Props = Parameters<typeof ChatTable>[0];
const show = (table: PipeTable, props: Partial<Props> = {}) =>
  act(() => root.render(<ChatTable table={table} copyText={async () => {}} {...props} />));

const heads = () => [...el.querySelectorAll("th")] as HTMLTableCellElement[];
const head = (name: string) => heads().find((h) => h.textContent?.includes(name)) as HTMLTableCellElement;
const sortBtn = (name: string) => head(name).querySelector("button") as HTMLButtonElement;
const column = (i: number) => [...el.querySelectorAll("tbody tr")].map((r) => r.children[i].textContent);
const button = (name: RegExp) =>
  [...el.querySelectorAll("button")].find((b) => name.test(b.textContent ?? b.getAttribute("aria-label") ?? "")) as
    | HTMLButtonElement
    | undefined;
const status = () => (el.querySelector('[data-role="sort-status"]') as HTMLElement).textContent;
const click = (b: Element | undefined) => act(() => (b as HTMLElement).click());

describe("the table", () => {
  it("says how many rows and columns, in words", () => {
    show(LAPTOPS);
    expect(el.textContent).toContain("3 rows");
    expect(el.textContent).toContain("3 columns");
    show(table("| a |\n| - |\n| 1 |"));
    expect(el.textContent).toContain("1 row");
    expect(el.textContent).not.toContain("1 rows");
  });

  it("has a real table with column headers, in the original order, unsorted", () => {
    show(LAPTOPS);
    expect(heads().map((h) => h.getAttribute("scope"))).toEqual(["col", "col", "col"]);
    expect(heads().map((h) => h.getAttribute("aria-sort"))).toEqual(["none", "none", "none"]);
    expect(column(0)).toEqual(["Zen 13", "Aero 14", "Book 15"]);
  });

  it("scrolls inside a focusable region named for its first column and row count", () => {
    show(LAPTOPS);
    const region = el.querySelector('[role="region"]') as HTMLElement;
    expect(region.tabIndex).toBe(0);
    expect(region.getAttribute("aria-label")).toBe("Table: Laptop, 3 rows");
  });

  it("sorts text A to Z, then Z to A, then back to the original order, and says so", () => {
    show(LAPTOPS);
    click(sortBtn("Laptop"));
    expect(head("Laptop").getAttribute("aria-sort")).toBe("ascending");
    expect(head("Price").getAttribute("aria-sort")).toBe("none");
    expect(column(0)).toEqual(["Aero 14", "Book 15", "Zen 13"]);
    expect(status()).toBe("Sorted by Laptop, A to Z.");
    click(sortBtn("Laptop"));
    expect(head("Laptop").getAttribute("aria-sort")).toBe("descending");
    expect(column(0)).toEqual(["Zen 13", "Book 15", "Aero 14"]);
    expect(status()).toBe("Sorted by Laptop, Z to A.");
    click(sortBtn("Laptop"));
    expect(head("Laptop").getAttribute("aria-sort")).toBe("none");
    expect(column(0)).toEqual(["Zen 13", "Aero 14", "Book 15"]);
    expect(status()).toBe("Original order.");
  });

  it("sorts a number column by value, not as text ($85 before $999 before $1,150)", () => {
    show(LAPTOPS);
    click(sortBtn("Price"));
    expect(column(1)).toEqual(["$85", "$999", "$1,150"]);
    expect(status()).toBe("Sorted by Price, low to high.");
    click(sortBtn("Price"));
    expect(column(1)).toEqual(["$1,150", "$999", "$85"]);
    expect(status()).toBe("Sorted by Price, high to low.");
  });

  it("an empty cell shows a dash, says empty to a screen reader, and sorts last either way", () => {
    show(LAPTOPS);
    click(sortBtn("Battery"));
    expect(column(2)[2]).toContain("–");
    expect(el.querySelector("tbody tr:last-child td:last-child .sr-only")?.textContent).toBe("empty");
    click(sortBtn("Battery"));
    expect(column(0)[2]).toBe("Book 15");
  });

  it("a number column is end-aligned, and so is a column the answer right-aligned", () => {
    show(LAPTOPS);
    expect(head("Price").className).toContain("is-end");
    expect(head("Laptop").className).not.toContain("is-end");
    show(table("| a | b |\n| --- | --: |\n| x | y |"));
    expect(head("b").className).toContain("is-end");
  });

  it("shows cell text as text: markup in a cell is not markup", () => {
    show(table("| a |\n| - |\n| <img src=x onerror=alert(1)> |"));
    expect(el.querySelector("img")).toBeNull();
    expect(el.querySelector("tbody td")?.textContent).toBe("<img src=x onerror=alert(1)>");
  });
});

describe("Copy", () => {
  it("copies the header and every row, tab-separated, in the order shown", async () => {
    const copyText = vi.fn(async () => {});
    show(LAPTOPS, { copyText });
    click(sortBtn("Price"));
    await act(async () => click(button(/^Copy$/)));
    expect(copyText).toHaveBeenCalledTimes(1);
    expect(copyText).toHaveBeenCalledWith(
      ["Laptop\tPrice\tBattery", "Book 15\t$85\t", "Aero 14\t$999\t11 h", "Zen 13\t$1,150\t14 h"].join("\n"),
    );
  });

  it("says Copied for two seconds, with the count in a status", async () => {
    show(LAPTOPS);
    await act(async () => click(button(/^Copy$/)));
    expect(button(/^Copied$/)).toBeTruthy();
    expect([...el.querySelectorAll('[role="status"]')].map((s) => s.textContent).join(" ")).toContain("Copied 3 rows.");
    await act(async () => {
      vi.advanceTimersByTime(2100);
    });
    expect(button(/^Copy$/)).toBeTruthy();
    expect(button(/^Copied$/)).toBeUndefined();
  });

  it("a refused copy says so in an alert and says how to do it by hand", async () => {
    show(LAPTOPS, {
      copyText: async () => {
        throw new Error("denied");
      },
    });
    await act(async () => click(button(/^Copy$/)));
    expect(el.querySelector('[role="alert"]')?.textContent).toBe("Couldn't copy. Select the table and press Ctrl+C.");
    expect(button(/^Copied$/)).toBeUndefined();
  });

  it("copies nothing while a paste is finishing (copyBlocked), and is still reachable by keyboard", async () => {
    const copyText = vi.fn(async () => {});
    show(LAPTOPS, { copyText, copyBlocked: true });
    const b = button(/^Copy$/)!;
    expect(b.getAttribute("aria-disabled")).toBe("true");
    expect(b.disabled).toBe(false);
    await act(async () => click(b));
    expect(copyText).not.toHaveBeenCalled();
  });

  it("past the draw limit the table draws that many rows, offers the rest, and Copy still takes all of them", async () => {
    const copyText = vi.fn(async () => {});
    show(LAPTOPS, { copyText, renderLimit: 2 });
    expect(column(0)).toHaveLength(2);
    expect(button(/Show all 3 rows/)).toBeTruthy();
    await act(async () => click(button(/^Copy$/)));
    expect((copyText.mock.calls[0] as unknown as string[])[0].split("\n")).toHaveLength(4);
    click(button(/Show all 3 rows/));
    expect(column(0)).toHaveLength(3);
    expect(button(/Show all/)).toBeUndefined();
  });
});

describe("Save", () => {
  it("has no Save buttons unless the page can save", () => {
    show(LAPTOPS);
    expect(button(/Save as CSV/)).toBeUndefined();
    expect(button(/Save as note/)).toBeUndefined();
  });

  it("each Save button asks its own handler, and only on the click", () => {
    const onSaveCsv = vi.fn();
    const onSaveNote = vi.fn();
    show(LAPTOPS, { onSaveCsv, onSaveNote });
    expect(onSaveCsv).not.toHaveBeenCalled();
    click(button(/Save as CSV/));
    expect(onSaveCsv).toHaveBeenCalledTimes(1);
    expect(onSaveNote).not.toHaveBeenCalled();
    click(button(/Save as note/));
    expect(onSaveNote).toHaveBeenCalledTimes(1);
  });

  // d326: what is saved is what is shown. The page says only which row goes where, never a cell.
  it("Save hands over the order on screen as row numbers, and nothing when the table is as written", () => {
    const onSaveCsv = vi.fn();
    const onSaveNote = vi.fn();
    show(LAPTOPS, { onSaveCsv, onSaveNote });
    click(button(/Save as CSV/));
    expect(onSaveCsv).toHaveBeenLastCalledWith(undefined);
    click(sortBtn("Price"));
    click(button(/Save as CSV/));
    expect(onSaveCsv).toHaveBeenLastCalledWith([2, 1, 0]);
    click(button(/Save as note/));
    expect(onSaveNote).toHaveBeenLastCalledWith([2, 1, 0]);
    click(sortBtn("Price"));
    click(sortBtn("Price"));
    click(button(/Save as CSV/));
    expect(onSaveCsv).toHaveBeenLastCalledWith(undefined);
  });
});
