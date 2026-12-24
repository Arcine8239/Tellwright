// @vitest-environment jsdom
import { beforeEach, describe, expect, it } from "vitest";
import { Reader } from "../src/reader";
import { zoom } from "../src/selectors/zoom";
import type { ReaderEvent, ReaderKind } from "../src/events";
import { loadFixture } from "./fixture";

const timing = { settleMs: 1500, heartbeatMs: 15000, lostAfterMs: 10000 };

describe("Zoom web client reader", () => {
  let events: ReaderEvent[];
  let reader: Reader;
  const of = <T extends ReaderKind["type"]>(type: T) =>
    events.map((e) => e.kind).filter((k): k is Extract<ReaderKind, { type: T }> => k.type === type);

  beforeEach(() => {
    events = [];
    loadFixture("zoom/in-call.html");
    reader = new Reader(document, zoom, (e) => events.push(e), timing);
  });

  it("zoom_web_participants: the participants list gives every name, without (Host, me)", () => {
    reader.tick(1000);
    expect(of("Participants")).toEqual([{ type: "Participants", names: ["Ada Lovelace", "Grace Hopper", "Sam Rivera"] }]);
    expect(events.every((e) => e.platform === "zoom")).toBe(true);
  });

  it("zoom_web_speaking: the speaking icon in the list names the speaker, and a change sends again", () => {
    reader.tick(1000);
    document.querySelector(".participants-icon__voip-speaking-icon")!.className = "participants-icon__voip-unmuted-icon";
    document.querySelector("#participants-list-2 .participants-icon__voip-unmuted-icon")!.className =
      "participants-icon__voip-speaking-icon";
    reader.tick(1250);
    expect(of("Speaking")).toEqual([
      { type: "Speaking", name: "Ada Lovelace" },
      { type: "Speaking", name: "Grace Hopper" },
    ]);
  });

  it("zoom_web_speaking: with the list closed, the active speaker's video frame names them", () => {
    document.querySelector(".participants-section-container")!.remove();
    reader.tick(1000);
    expect(of("Speaking")).toEqual([{ type: "Speaking", name: "Ada Lovelace" }]);
  });

  it("zoom_web_captions: a caption is named by its avatar and sent once it settles", () => {
    const item = () => document.querySelector(".live-transcription-subtitle__item")!;
    reader.tick(1000);
    item().textContent = "Can everyone see my screen now?";
    reader.tick(1500);
    reader.tick(3100);
    expect(of("Caption")).toEqual([{ type: "Caption", name: "Ada Lovelace", text: "Can everyone see my screen now?" }]);
  });

  it("zoom_web_captions: a new caption line from someone else flushes the last one", () => {
    reader.tick(1000);
    document.querySelector(".live-transcription-subtitle__box > div")!.remove();
    document
      .querySelector(".live-transcription-subtitle__box")!
      .insertAdjacentHTML(
        "beforeend",
        `<div><img src="https://zoom.example/p/grace.png" alt="" /><span class="live-transcription-subtitle__item">Yes we can</span></div>`,
      );
    reader.tick(1200);
    reader.tick(3000);
    expect(of("Caption")).toEqual([
      { type: "Caption", name: "Ada Lovelace", text: "Can everyone see my screen" },
      { type: "Caption", name: "Grace Hopper", text: "Yes we can" },
    ]);
  });

  it("the installed-app shell frame stays silent; the call frame reports", () => {
    loadFixture("zoom/pwa-shell.html");
    reader.tick(1000);
    reader.tick(20000);
    expect(events).toEqual([]);
  });
});
