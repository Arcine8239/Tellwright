// @vitest-environment happy-dom
// The Planner's ruling on Copy, as the table shows it: what lands on the clipboard is guarded, the note
// appears only when something was, nothing past the header is lost on screen, and a mixed-unit column
// sorts as text (the sort line says which).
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
const copyOf = async (t: PipeTable) => {
  const copied: string[] = [];
  await act(async () => root.render(<ChatTable table={t} copyText={async (s) => void copied.push(s)} />));
  await act(async () => void [...el.querySelectorAll("button")].find((b) => /^Copy$/.test(b.textContent ?? ""))!.click());
  return copied[0];
};
const statusText = () => [...el.querySelectorAll('[role="status"]')].map((n) => n.textContent).join(" | ");

describe("Copy guards what a spreadsheet would run", () => {
  const FORMULA = table('| Site | Note |\n| --- | --- |\n| a | =HYPERLINK("http://x","y") |\n| b | -5 |');

  it("the clipboard gets the guarded cell and the plain number untouched", async () => {
    expect(await copyOf(FORMULA)).toBe("Site\tNote\na\t\"'=HYPERLINK(\"\"http://x\"\",\"\"y\"\")\"\nb\t-5");
  });

  it("the note says how many were guarded, and only when some were", async () => {
    await copyOf(FORMULA);
    expect(statusText()).toContain("A ' was added to 1 cell so a spreadsheet won't run it.");
    await act(async () => void vi.advanceTimersByTime(7000));
    const two = table("| a | b |\n| - | - |\n| =1 | @x |");
    await copyOf(two);
    expect(statusText()).toContain("A ' was added to 2 cells so a spreadsheet won't run them.");
  });

  it("a table with nothing to guard says nothing about it", async () => {
    await copyOf(table("| a | b |\n| - | - |\n| 1 | -2 |"));
    expect(statusText()).not.toContain("was added");
    expect(statusText()).toContain("Copied 1 row.");
  });
});

describe("nothing past the header is lost", () => {
  const WIDE = table("| a | b | c |\n| --- | --- | --- |\n| 1 | 2 | 3 | 4 | 5 |");
  it("draws five columns with the blank-named ones named Column 4 and Column 5", async () => {
    await act(async () => root.render(<ChatTable table={WIDE} copyText={async () => {}} />));
    expect([...el.querySelectorAll("th")].map((h) => h.textContent?.trim())).toEqual(["a", "b", "c", "Column 4", "Column 5"]);
    expect([...el.querySelectorAll("tbody td")].map((d) => d.textContent)).toEqual(["1", "2", "3", "4", "5"]);
  });
  it("and Copy takes all five", async () => {
    expect(await copyOf(WIDE)).toBe("a\tb\tc\tColumn 4\tColumn 5\n1\t2\t3\t4\t5");
  });
});

describe("a mixed-unit column sorts as text", () => {
  const sortLine = async (md: string) => {
    await act(async () => root.render(<ChatTable table={table(md)} copyText={async () => {}} />));
    await act(async () => void el.querySelector<HTMLButtonElement>("th button")!.click());
    return statusText();
  };
  it("kg and g together: A to Z, in text order", async () => {
    const line = await sortLine("| w |\n| - |\n| 5 kg |\n| 5 g |\n| 2 kg |");
    expect(line).toContain("A to Z");
    expect([...el.querySelectorAll("tbody td")].map((d) => d.textContent)).toEqual(["2 kg", "5 g", "5 kg"]);
  });
  it("one unit throughout: low to high, as numbers", async () => {
    const line = await sortLine("| w |\n| - |\n| 5 kg |\n| 10 kg |\n| 2 kg |");
    expect(line).toContain("low to high");
    expect([...el.querySelectorAll("tbody td")].map((d) => d.textContent)).toEqual(["2 kg", "5 kg", "10 kg"]);
  });
});
