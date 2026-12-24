// @vitest-environment happy-dom
// vc-hunt-L29: stopping a recording that isn't the meeting on screen only changed the button's label.
// The open meeting's view announces its own status; the page announces a stop no view would say.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({ rows: [] as { id: number; status: string }[] }));

vi.mock("@/bindings", () => ({
  commands: {},
  events: { meeting: { listen: async () => () => {} } },
}));
vi.mock("@tauri-apps/plugin-os", () => ({ platform: () => "windows" }));
vi.mock("@/ipc", () => {
  const ok = (data: unknown) => Promise.resolve({ status: "ok", data });
  return {
    ipc: {
      meeting: {
        meetingList: () => ok(h.rows),
        meetingStop: () => {
          h.rows = h.rows.map((r) => (r.status === "recording" ? { ...r, status: "processing" } : r));
          return ok(1);
        },
      },
    },
  };
});
// The meeting and settings views aren't under test.
vi.mock("../meetings/MeetingView", () => ({ MeetingView: ({ id }: { id: number }) => <p data-meeting-view={id} /> }));
vi.mock("../meetings/MeetingSettings", () => ({ MeetingSettings: () => null }));

import { MeetingsRoute } from "./meetings";

let root: Root;
let host: HTMLElement;

const flush = () => act(async () => {});
const meeting = (id: number, startedAt: string, status: string) => ({
  id,
  started_at: startedAt,
  ended_at: null,
  platform: null,
  title: `Meeting ${id}`,
  status,
});
const region = () => host.querySelector<HTMLElement>('[data-testid="meetings-announce"]');
const click = async (el: Element | null | undefined) => {
  await act(async () => (el as HTMLElement).click());
  await flush();
};
const button = (text: string) => [...host.querySelectorAll("button")].find((b) => b.textContent === text);
const open = (id: number) => click(host.querySelector(`[data-meeting-id="${id}"]`));

beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({ lng: "en", resources: { en: { translation: en } } });
});

beforeEach(async () => {
  h.rows = [meeting(2, "2026-12-02T10:00:00Z", "ready"), meeting(1, "2026-12-01T10:00:00Z", "recording")];
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  act(() => root.render(<MeetingsRoute />));
  await flush();
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

describe("a stopped recording is announced (vc-hunt-L29)", () => {
  it("says it when the meeting on screen is another one", async () => {
    await open(2);
    // The region is there before the stop, so a screen reader hears its text change.
    const before = region();
    expect(before?.getAttribute("role")).toBe("status");
    expect(before?.textContent).toBe("");
    await click(button(en.meetings.stop));
    expect(region()).toBe(before);
    expect(region()?.textContent).toBe(en.meetings.announce.stopped);
  });

  it("says it when the settings are on screen", async () => {
    await click(button(en.meetings.settingsTitle));
    await click(button(en.meetings.stop));
    expect(region()?.textContent).toBe(en.meetings.announce.stopped);
  });

  it("leaves it to the meeting's own view when that meeting is on screen", async () => {
    await open(1);
    await click(button(en.meetings.stop));
    expect(region()?.textContent).toBe("");
  });
});

// Daylight: the list and a meeting are separate pages.
describe("a meeting is its own page", () => {
  const view = () => host.querySelector("[data-meeting-view]");

  it("starts on the list, opens the row that is picked, and comes back to that row", async () => {
    expect(view()).toBeNull();
    await open(1);
    await act(() => new Promise((done) => requestAnimationFrame(() => done(undefined))));
    expect(view()?.getAttribute("data-meeting-view")).toBe("1");
    expect(host.querySelector("[data-meeting-id]")).toBeNull();
    const back = button(en.meetings.backToMeetings)!;
    expect(document.activeElement).toBe(back);
    const said = document.getElementById(back.getAttribute("aria-describedby")!)!;
    expect(said.textContent).toBeTruthy();
    await click(back);
    await act(() => new Promise((done) => requestAnimationFrame(() => done(undefined))));
    expect(view()).toBeNull();
    expect(document.activeElement?.getAttribute("data-meeting-id")).toBe("1");
  });

  it("offers Stop on a past meeting's page while another records, and no Start", async () => {
    await open(2);
    expect(button(en.meetings.stop)).toBeTruthy();
    expect(button(en.meetings.start)).toBeFalsy();
  });
});

describe("the list's banner: the next or running call", () => {
  const banner = () => host.querySelector(".w-banner");

  it("holds the running meeting's name, its time and Stop, and the button is nowhere else", () => {
    expect(banner()?.textContent).toContain("Meeting 1");
    expect(banner()?.querySelector('[data-testid="meeting-clock"]')).toBeTruthy();
    expect(banner()?.contains(button(en.meetings.stop)!)).toBe(true);
    expect([...host.querySelectorAll("button")].filter((b) => b.textContent === en.meetings.stop)).toHaveLength(1);
  });

  it("is on the running meeting's page too, with the only Stop there", async () => {
    await open(1);
    expect(banner()?.querySelector('[data-testid="meeting-clock"]')).toBeTruthy();
    expect([...host.querySelectorAll("button")].filter((b) => b.textContent === en.meetings.stop)).toEqual([button(en.meetings.stop)]);
    expect(banner()?.contains(button(en.meetings.stop)!)).toBe(true);
  });

  it("isn't on another meeting's page, where Stop stays at the top", async () => {
    await open(2);
    expect(banner()).toBeNull();
    expect(button(en.meetings.stop)).toBeTruthy();
  });
});
