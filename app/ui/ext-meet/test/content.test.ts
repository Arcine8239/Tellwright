// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { startReading } from "../src/content";
import type { SelectorTable } from "../src/selectors/table";
import type { ReaderEvent } from "../src/events";

const table: SelectorTable = {
  platform: "meet",
  inCall: ["[data-call]"],
  participant: { item: ["li"], name: [""] },
  speaking: { item: [".talking"], name: [""] },
  caption: { region: ["#cc"], block: [".cap"], name: [".who"], text: [".said"] },
};

describe("startReading", () => {
  let sent: ReaderEvent[];
  let stop: () => void;

  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime(1_700_000_000_000);
    sent = [];
    document.body.innerHTML = `<main data-call><ul><li>Ada</li></ul></main>`;
  });
  afterEach(() => {
    stop?.();
    vi.useRealTimers();
  });

  it("reads the page at once and stamps events with the wall clock", () => {
    stop = startReading(table, (e) => sent.push(e));
    expect(sent[0]).toEqual({ t_ms: 1_700_000_000_000, platform: "meet", kind: { type: "Participants", names: ["Ada"] } });
  });

  it("reads again shortly after the page changes", async () => {
    stop = startReading(table, (e) => sent.push(e));
    document.querySelector("ul")!.insertAdjacentHTML("beforeend", "<li>Grace</li>");
    await vi.advanceTimersByTimeAsync(300);
    expect(sent.map((e) => e.kind).filter((k) => k.type === "Participants")).toHaveLength(2);
  });

  it("keeps a timer going so a caption settles and the heartbeat goes out with no page changes", async () => {
    stop = startReading(table, (e) => sent.push(e));
    await vi.advanceTimersByTimeAsync(16_000);
    expect(sent.map((e) => e.kind).filter((k) => k.type === "Status")).toHaveLength(2);
  });

  it("stops for good when the extension was reloaded under the page (send throws)", async () => {
    let calls = 0;
    stop = startReading(table, () => {
      calls++;
      throw new Error("Extension context invalidated.");
    });
    document.querySelector("ul")!.insertAdjacentHTML("beforeend", "<li>Grace</li>");
    await vi.advanceTimersByTimeAsync(20_000);
    expect(calls).toBe(1);
  });

  it("stop() ends the timer and the page watch", async () => {
    stop = startReading(table, (e) => sent.push(e));
    stop();
    const before = sent.length;
    document.querySelector("ul")!.insertAdjacentHTML("beforeend", "<li>Grace</li>");
    await vi.advanceTimersByTimeAsync(20_000);
    expect(sent).toHaveLength(before);
  });
});
