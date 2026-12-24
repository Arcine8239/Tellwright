// @vitest-environment happy-dom
// vc-hunt-M3: a meeting's error (recording or summary) reaches the user from any tab, as the app's
// notice, and the notice's action opens the meeting. On the Meetings tab the page shows it in place,
// so it shows once.
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  onMeeting: [] as ((e: { payload: unknown }) => void)[],
  rows: [] as unknown[],
}));

vi.mock("@/bindings", () => ({
  commands: { dismissNotice: async () => {}, getActiveNotices: async () => [] },
  events: {
    meeting: {
      listen: async (fn: (e: { payload: unknown }) => void) => {
        h.onMeeting.push(fn);
        return () => {
          h.onMeeting = h.onMeeting.filter((f) => f !== fn);
        };
      },
    },
    noticesChanged: { listen: async () => () => {} },
  },
}));
vi.mock("@tauri-apps/plugin-os", () => ({ platform: () => "windows" }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: async () => {} }));
vi.mock("@/ipc", () => ({
  ipc: { meeting: { meetingList: async () => ({ status: "ok", data: h.rows }) } },
}));
// The page's meeting and settings views aren't under test: which meeting is open is enough.
vi.mock("./MeetingView", () => ({
  MeetingView: ({ id }: { id: number }) => <p data-meeting-view={id} />,
}));
vi.mock("./MeetingSettings", () => ({ MeetingSettings: () => null }));

import { NoticePanel } from "@/components/notices/NoticePanel";
import { useNoticeStore } from "@/stores/noticeStore";
import { registerSectionOpener } from "@/app/sectionNav";
import { MeetingsRoute } from "@/app/routes/meetings";
import { MeetingAlerts } from "./alerts";

let root: Root;
let host: HTMLElement;
let opened: string[];
let unregister: () => void;

const flush = () => act(async () => {});
const render = async (node: ReactNode) => {
  act(() => root.render(node));
  await flush();
};
const emit = async (payload: unknown) => {
  act(() => h.onMeeting.forEach((fn) => fn({ payload })));
  await flush();
};
/** An element's text without its screen-reader-only parts (a notice title's level word, vc-hunt-L30). */
const visible = (el: Element) => {
  const copy = el.cloneNode(true) as Element;
  copy.querySelectorAll(".sr-only").forEach((e) => e.remove());
  return copy.textContent;
};
/** How many times `text` is on screen: in the page or the notice card, not the screen reader's copy. */
const shown = (text: string) =>
  [...host.querySelectorAll("p")].filter((p) => !p.closest(".sr-only") && visible(p) === text).length;
const button = (text: string) => [...host.querySelectorAll("button")].find((b) => b.textContent === text);

const meeting = (id: number, startedAt: string) => ({
  id,
  started_at: startedAt,
  ended_at: null,
  platform: null,
  title: `Meeting ${id}`,
  status: "ready",
});

beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({ lng: "en", resources: { en: { translation: en } } });
});

beforeEach(() => {
  h.onMeeting = [];
  h.rows = [];
  opened = [];
  unregister = registerSectionOpener((section) => opened.push(section));
  useNoticeStore.setState({ local: [], toasts: [], panelOpen: false });
  vi.spyOn(console, "warn").mockImplementation(() => {});
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  unregister();
  vi.restoreAllMocks();
});

describe("meeting errors from any tab (vc-hunt-M3)", () => {
  it("with the Meetings tab closed, a meeting error shows as the app's notice", async () => {
    await render(
      <>
        <MeetingAlerts />
        <NoticePanel />
      </>,
    );
    await emit({ type: "Error", message: "the recorder stopped" });
    expect(shown(en.meetings.errors.core)).toBe(1);
  });

  it("keeps a known cause's meaning", async () => {
    await render(
      <>
        <MeetingAlerts />
        <NoticePanel />
      </>,
    );
    await emit({ type: "Error", message: "The meeting audio wasn't saved cleanly: disk full" });
    expect(shown(en.meetings.errors.audio)).toBe(1);
    expect(shown(en.meetings.errors.core)).toBe(0);
  });

  it("with the Meetings tab open, the error shows once, in the page", async () => {
    await render(
      <>
        <MeetingAlerts />
        <MeetingsRoute />
        <NoticePanel />
      </>,
    );
    await emit({ type: "Error", message: "the recorder stopped" });
    expect(shown(en.meetings.errors.core)).toBe(1);
    expect(host.querySelector("[data-notices]")).toBeNull();
    expect(useNoticeStore.getState().local).toEqual([]);
  });

  it("after the Meetings tab closes, an error shows as the app's notice again", async () => {
    await render(
      <>
        <MeetingAlerts />
        <MeetingsRoute />
        <NoticePanel />
      </>,
    );
    await render(
      <>
        <MeetingAlerts />
        <NoticePanel />
      </>,
    );
    await emit({ type: "Error", message: "the recorder stopped" });
    expect(shown(en.meetings.errors.core)).toBe(1);
    expect(host.querySelector("[data-notices]")?.textContent).toContain(en.meetings.errors.core);
  });

  it("the error's notice opens the Meetings tab", async () => {
    await render(
      <>
        <MeetingAlerts />
        <NoticePanel />
      </>,
    );
    await emit({ type: "Error", message: "the recorder stopped" });
    act(() => button(en.meetings.alerts.open)!.click());
    expect(opened).toEqual(["meetings"]);
  });

  it("a failed summary shows with its reason, and its notice opens that meeting", async () => {
    h.rows = [meeting(7, "2026-11-28T09:00:00Z"), meeting(9, "2026-11-29T09:00:00Z")];
    await render(
      <>
        <MeetingAlerts />
        <NoticePanel />
      </>,
    );
    await emit({ type: "SummaryFailed", id: 7, message: "The summary model ran out of memory" });
    expect(shown(en.meetings.alerts.summaryFailed)).toBe(1);
    expect(shown("The summary model ran out of memory")).toBe(1);
    act(() => button(en.meetings.alerts.openMeeting)!.click());
    expect(opened).toEqual(["meetings"]);
    // The app switches to the Meetings tab: it opens on meeting 7, not the newest (9).
    await render(
      <>
        <MeetingAlerts />
        <MeetingsRoute />
        <NoticePanel />
      </>,
    );
    expect(host.querySelector("[data-meeting-view]")?.getAttribute("data-meeting-view")).toBe("7");
  });

  it("with the Meetings tab open, a failed summary adds no notice", async () => {
    await render(
      <>
        <MeetingAlerts />
        <MeetingsRoute />
        <NoticePanel />
      </>,
    );
    await emit({ type: "SummaryFailed", id: 7, message: "The summary model ran out of memory" });
    expect(useNoticeStore.getState().local).toEqual([]);
  });

  it("a summary written after all ends its failure's notice", async () => {
    await render(
      <>
        <MeetingAlerts />
        <NoticePanel />
      </>,
    );
    await emit({ type: "SummaryFailed", id: 7, message: "The summary model ran out of memory" });
    expect(useNoticeStore.getState().local).toHaveLength(1);
    await emit({ type: "SummaryReady", id: 7 });
    expect(useNoticeStore.getState().local).toEqual([]);
  });
});
