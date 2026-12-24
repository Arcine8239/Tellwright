// @vitest-environment happy-dom
// chat-5: the exact card for Save as CSV / Save as note. Core opens the native dialog first and then
// the approval with the real path, so the card shows what was chosen, never asks for a path, and
// writes nothing itself: Allow is the user's click and says what it will do. Whatever the answer or
// the file name contains is shown left-to-right, like every approval card (a right-to-left name must
// not reorder what the user approves).
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "../../i18n/locales/en/translation.json";
import { SaveCard, type SaveCardProps } from "./SaveCard";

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
  el = document.createElement("div");
  document.body.append(el);
  root = createRoot(el);
});
afterEach(() => {
  act(() => root.unmount());
  el.remove();
});

const STAYS = "Tellwright saves this where you choose and doesn't send it anywhere.";
const SYNCED = "This folder syncs to the cloud, so the file will be uploaded.";

const base: SaveCardProps = {
  kind: "csv",
  path: "C:\\Users\\Sam\\Documents\\laptops.csv",
  rows: 12,
  columns: 4,
  bytes: 1229,
  phase: "ask",
  onAllow: () => {},
  onCancel: () => {},
  onDone: () => {},
};
const show = (props: Partial<SaveCardProps> = {}) => act(() => root.render(<SaveCard {...base} {...props} />));
const button = (name: RegExp) => [...el.querySelectorAll("button")].find((b) => name.test(b.textContent ?? "")) as HTMLButtonElement | undefined;
const click = (b: HTMLElement | undefined) => act(() => b!.click());

describe("the card that asks", () => {
  it("Save as CSV: says what, where, how much, and that Tellwright sends it nowhere", () => {
    show();
    expect(el.querySelector("h3")?.textContent).toBe("Save this table as a CSV file?");
    expect(el.textContent).toContain("C:\\Users\\Sam\\Documents\\laptops.csv");
    expect(el.textContent).toContain("12 rows, 4 columns, in the order shown.");
    expect(el.textContent).toContain("about 1.2 KB");
    expect(el.textContent).toContain(STAYS);
  });

  // d319: "Nothing is sent anywhere" was false for a folder that syncs. Core says whether it does.
  it.each(["csv", "note"] as const)("a %s folder that doesn't sync: no word of an upload", (kind) => {
    show({ kind, synced: false });
    expect(el.textContent).toContain(STAYS);
    expect(el.textContent).not.toContain(SYNCED);
  });
  it.each(["csv", "note"] as const)("a %s folder that syncs: the card says the file will be uploaded, and nothing else", (kind) => {
    show({ kind, synced: true });
    expect(el.textContent).toContain(SYNCED);
    expect(el.textContent).not.toContain(STAYS);
    expect(el.textContent).not.toContain("send it anywhere");
  });

  it("Save as note: its own title and button", () => {
    show({ kind: "note", path: "C:\\Users\\Sam\\Documents\\Whisper\\notes\\Laptops.md" });
    expect(el.querySelector("h3")?.textContent).toBe("Save this table as a note?");
    expect(button(/^Save note$/)).toBeTruthy();
    expect(button(/^Save file$/)).toBeUndefined();
  });

  it("is a labelled group that holds no focus on its own", () => {
    show();
    const card = el.querySelector('[role="group"]') as HTMLElement;
    expect(card.getAttribute("aria-labelledby")).toBe(el.querySelector("h3")?.id);
    expect(card.tabIndex).toBe(-1);
    expect(document.activeElement).toBe(document.body);
  });

  it("the path and file name read left-to-right, whatever they contain", () => {
    show({ path: "C:\\Users\\\u05e9\u05dc\u05d5\u05dd\\\u05d8\u05d1\u05dc\u05d4.csv" });
    const path = [...el.querySelectorAll("[dir]")].find((n) => n.textContent?.includes("\u05d8\u05d1\u05dc\u05d4"));
    expect(path?.getAttribute("dir")).toBe("ltr");
  });

  // d242: each folder and file name is its own isolate, so a right-to-left name can't pull the numbers or
  // names beside it to its other side, and a hidden direction override stays inside its own name.
  const names = () => [...el.querySelectorAll(".cs-path bdi")].map((b) => b.textContent);
  it.each(["ask", "saved"] as const)("%s: each name in the path is isolated between its separators", (phase) => {
    const path = "C:\\Users\\\u05e9\u05dc\u05d5\u05dd\\2024\\\u05d3\u05d5\u05d3 7.csv";
    show({ phase, path });
    expect(names()).toEqual(["C:", "Users", "\u05e9\u05dc\u05d5\u05dd", "2024", "\u05d3\u05d5\u05d3 7.csv"]);
    const span = el.querySelector(".cs-path")!;
    expect(span.getAttribute("dir")).toBe("ltr");
    expect(span.textContent).toBe(path);
  });

  it("forward slashes and a network path divide the same way, and a direction override stays in its name", () => {
    show({ path: "C:/Users/in\u202Evoices/2024.csv" });
    expect(names()).toEqual(["C:", "Users", "in\u202Evoices", "2024.csv"]);
    show({ path: "\\\\nas\\share\\a.csv" });
    expect(names()).toEqual(["nas", "share", "a.csv"]);
    expect(el.querySelector(".cs-path")!.textContent).toBe("\\\\nas\\share\\a.csv");
  });

  it("one row and one column are singular", () => {
    show({ rows: 1, columns: 1 });
    expect(el.textContent).toContain("1 row, 1 column, in the order shown.");
  });

  it("Allow runs the save once; Cancel runs cancel; neither runs on its own", () => {
    const onAllow = vi.fn();
    const onCancel = vi.fn();
    show({ onAllow, onCancel });
    expect(onAllow).not.toHaveBeenCalled();
    click(button(/^Save file$/));
    expect(onAllow).toHaveBeenCalledTimes(1);
    click(button(/^Cancel$/));
    expect(onCancel).toHaveBeenCalledTimes(1);
  });
});

describe("what the card warns about", () => {
  it("cells that Excel would run as formulas, only for a CSV that has some", () => {
    show({ formulaCells: 3 });
    expect(el.textContent).toContain("3 cells start with =, +, -, @, a tab or a line break, or have =, +, - or @ after a ;.");
    expect(el.textContent).toContain("Tellwright puts a ' before it");
    show({ formulaCells: 1 });
    expect(el.textContent).toContain("1 cell starts with");
    show({ formulaCells: 0 });
    expect(el.textContent).not.toContain("with =, +");
    show({ kind: "note", formulaCells: 3 });
    expect(el.textContent).not.toContain("with =, +");
  });

  it("a name that is already taken says Saving replaces it", () => {
    show({ replaces: true });
    expect(el.textContent).toContain("A file with this name is already there. Saving replaces it.");
    show({ replaces: false });
    expect(el.textContent).not.toContain("already there");
  });
});

describe("while and after it saves", () => {
  it("saving: Allow is busy and does not run twice; Cancel is off", () => {
    const onAllow = vi.fn();
    show({ phase: "saving", onAllow });
    const b = button(/Saving/)!;
    expect(b.getAttribute("aria-busy")).toBe("true");
    click(b);
    expect(onAllow).not.toHaveBeenCalled();
    expect(button(/^Cancel$/)!.disabled).toBe(true);
  });

  it("saved: says where, in a status, with Show in folder only when the page can and Done", () => {
    const onDone = vi.fn();
    const onShow = vi.fn();
    show({ phase: "saved", onDone, onShow });
    expect(el.querySelector('[role="status"]')?.textContent).toContain("Saved to C:\\Users\\Sam\\Documents\\laptops.csv");
    expect(button(/^Save file$/)).toBeUndefined();
    click(button(/^Show in folder$/));
    expect(onShow).toHaveBeenCalledTimes(1);
    click(button(/^Done$/));
    expect(onDone).toHaveBeenCalledTimes(1);
    show({ phase: "saved", onShow: undefined });
    expect(button(/Show in folder/)).toBeUndefined();
  });

  it("saved: the path in the sentence reads left-to-right too, whatever it contains", () => {
    show({ phase: "saved", path: "C:\\Users\\שלום\\טבלה.csv" });
    const status = el.querySelector('[role="status"]')!;
    const path = [...status.querySelectorAll("[dir]")].find((n) => n.textContent?.includes("טבלה"));
    expect(path?.getAttribute("dir")).toBe("ltr");
    expect(status.textContent).toContain("Saved to ");
  });

  it("failed: says why in an alert, offers no retry (the yes is used up), and says how to try again", () => {
    const onAllow = vi.fn();
    const onDone = vi.fn();
    show({ phase: "failed", error: "Couldn't write to that folder. Choose another place.", onAllow, onDone });
    expect(el.querySelector('[role="alert"]')?.textContent).toBe("Couldn't write to that folder. Choose another place.");
    expect(el.textContent).toContain("To try again, press Save on the table again.");
    expect([...el.querySelectorAll("button")].map((b) => b.textContent)).toEqual(["Close"]);
    click(button(/^Close$/));
    expect(onDone).toHaveBeenCalledTimes(1);
    expect(onAllow).not.toHaveBeenCalled();
  });
});
