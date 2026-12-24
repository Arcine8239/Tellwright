// @vitest-environment happy-dom
// vc-hunt-L1: a meeting whose summary failed says why on its list badge (the badge's title), from the
// reason the core stored (row.failure); without one the badge has no title.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";
import type { MeetingRow } from "@/bindings";
import { MeetingList } from "./MeetingList";

const row = (over: Partial<MeetingRow> = {}): MeetingRow => ({
  id: 1,
  started_at: "2026-11-29T09:00:00Z",
  ended_at: "2026-11-29T09:45:00Z",
  platform: null,
  title: "Budget review",
  status: "failed",
  failure: null,
  ...over,
});

let root: Root;
let host: HTMLElement;

beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({ lng: "en", resources: { en: { translation: en } } });
});

beforeEach(() => {
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

const list = (rows: MeetingRow[]) => act(() => root.render(<MeetingList rows={rows} onOpen={() => {}} />));

describe("a failed meeting's badge says why (vc-hunt-L1)", () => {
  it("titles the Summary failed badge with the stored reason", () => {
    list([row({ failure: "The summary model ran out of memory" })]);
    const titled = host.querySelector("[title]");
    expect(titled?.getAttribute("title")).toBe("The summary model ran out of memory");
    expect(titled?.textContent).toBe(en.meetings.status.failed);
  });

  it("gives the badge no title when no reason is stored", () => {
    list([row({ failure: null })]);
    expect(host.textContent).toContain(en.meetings.status.failed);
    expect(host.querySelector("[title]")).toBeNull();
  });

  it("gives the badge no title when the core doesn't send the field", () => {
    list([row()]);
    expect(host.querySelector("[title]")).toBeNull();
  });
});

// dictfe-f4-seam-L4: the crash flow reads a row's length by this id, so a change of the row's styling
// can't read as a meeting with no recorded end.
describe("a row's length is found by its id (dictfe-f4-seam-L4)", () => {
  const lengths = () => Array.from(host.querySelectorAll('[data-testid="meeting-length"]'), (e) => e.textContent);

  it("holds the recorded length, and is empty without an end", () => {
    list([row(), row({ id: 2, ended_at: null })]);
    expect(lengths()).toEqual(["45:00", ""]);
  });
});

describe("who was in it", () => {
  const sub = () => host.querySelector(".w-row__sub")!.textContent;

  it("names them under the title, and counts past three", () => {
    list([row({ status: "ready", platform: "meet", people: ["Alex", "Jordan", "Mei"] })]);
    expect(sub()).toBe("Alex, Jordan, and Mei");
    list([row({ status: "ready", people: ["Alex", "Jordan", "Mei", "Tom"] })]);
    expect(sub()).toBe("Alex, Jordan, and 2 others");
  });

  it("says where the call was when nobody is named", () => {
    list([row({ status: "ready", platform: "meet", people: [] })]);
    expect(sub()).toBe(en.meetings.platform.meet);
  });
});

describe("the list by day", () => {
  it("heads each day, and an arrow moves across the heading", () => {
    const opened: number[] = [];
    act(() =>
      root.render(
        <MeetingList
          rows={[row({ id: 2, started_at: new Date().toISOString() }), row({ id: 1, started_at: "2026-11-29T09:00:00Z" })]}
          onOpen={(id) => opened.push(id)}
        />,
      ),
    );
    const heads = Array.from(host.querySelectorAll("h2"), (h) => h.textContent);
    expect(heads).toHaveLength(2);
    expect(heads[0]).toBe(en.meetings.day.today);
    const first = host.querySelector<HTMLButtonElement>('[data-meeting-id="2"]')!;
    act(() => {
      first.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }));
    });
    expect(opened).toEqual([]);
    expect(document.activeElement?.getAttribute("data-meeting-id")).toBe("1");
    act(() => first.click());
    expect(opened).toEqual([2]);
  });
});
