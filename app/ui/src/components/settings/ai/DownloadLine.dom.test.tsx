// @vitest-environment happy-dom
// The small download line in setup and the app: it says where a download stands, and says once that the
// writing models have arrived.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";
import type { ModelsDownload } from "./download";

const h = vi.hoisted(() => ({
  download: undefined as unknown,
  hold: undefined as Promise<void> | undefined,
  send: undefined as ((e: unknown) => void) | undefined,
  notices: [] as unknown[],
}));
vi.mock("./download", () => ({
  downloadApi: {
    plan: async () => {
      await h.hold;
      return { download: h.download };
    },
    onChanged: async (f: (e: unknown) => void) => ((h.send = f), () => {}),
  },
}));
vi.mock("@/stores/noticeStore", () => ({
  useNoticeStore: { getState: () => ({ notify: (n: unknown) => h.notices.push(n) }) },
}));

import { DownloadLine } from "./DownloadLine";

const L = en.aiModels.downloadLine;
const GB = 1_000_000_000;
const report = (over: Partial<ModelsDownload> = {}): ModelsDownload => ({
  set: "full", state: "running", reason: null, done_bytes: 4.3 * GB, total_bytes: 8.6 * GB, speech_ready: false, ...over,
});
const idle = report({ set: null, state: "idle", done_bytes: 0, total_bytes: 0 });
const fill = (s: string, done = "4.3 GB", total = "8.6 GB") => s.replace("{{done}}", done).replace("{{total}}", total);

beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({ resources: { en: { translation: en } }, lng: "en", interpolation: { escapeValue: false } });
});
let root: Root;
let opened: number;
beforeEach(() => {
  h.download = idle;
  h.hold = undefined;
  h.send = undefined;
  h.notices = [];
  opened = 0;
  const host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  document.body.innerHTML = "";
});
const flush = () => act(async () => void (await new Promise((r) => setTimeout(r, 0))));
const mount = async () => {
  await act(async () => root.render(<DownloadLine onOpen={() => opened++} />));
  await flush();
};
const send = async (over: Partial<ModelsDownload>) => {
  await act(async () => h.send!(report(over)));
  await flush();
};
const text = () => document.body.textContent ?? "";
const bar = () => document.querySelector('[role="progressbar"]');

describe("The download line", () => {
  it("is not there while nothing is downloading", async () => {
    await mount();
    expect(document.body.firstElementChild!.innerHTML).toBe("");
  });

  it("finds a download already going, says how far, and opens the download", async () => {
    h.download = report();
    await mount();
    expect(text()).toContain(fill(L.running));
    expect(bar()?.getAttribute("aria-valuenow")).toBe("50");
    await act(async () => document.querySelector("button")!.click());
    expect(opened).toBe(1);
  });

  it("follows the reports, and goes when it is done", async () => {
    await mount();
    await send({ set: "agent" });
    expect(text()).toContain(fill(L.runningAgent));
    await send({ state: "checking" });
    expect(text()).toContain(L.checking);
    await send({ state: "paused" });
    expect(text()).toContain(L.paused);
    await send({ state: "failed", reason: "offline" });
    expect(text()).toContain(L.failed);
    await send({ state: "done" });
    expect(document.body.firstElementChild!.innerHTML).toBe("");
  });

  it("says dictation is ready once the speech files are in", async () => {
    await mount();
    await send({ speech_ready: true });
    expect(text()).toContain(fill(L.speechReady));
  });

  it("keeps a newer report when the first read comes late", async () => {
    let answer = () => {};
    h.hold = new Promise<void>((r) => (answer = r));
    await mount();
    await send({ state: "paused" });
    h.download = report();
    answer();
    await flush();
    expect(text()).toContain(L.paused);
  });

  it("says once that drafts and summaries are on, when the writing models arrive", async () => {
    await mount();
    await send({});
    await send({ state: "done" });
    await send({ state: "done" });
    expect(h.notices).toEqual([{ title: L.readyTitle, detail: L.readyDetail, level: "info", key: "writing-models-ready" }]);
  });

  it("gives no such notice for speech, the agent, or a download finished before", async () => {
    h.download = report({ state: "done" });
    await mount();
    await send({ set: "speech", state: "done" });
    await send({ set: "agent", state: "done" });
    expect(h.notices).toEqual([]);
  });
});
