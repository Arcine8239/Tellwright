// @vitest-environment jsdom
import { beforeEach, describe, expect, it } from "vitest";
import { Reader } from "../src/reader";
import { meet } from "../src/selectors/meet";
import type { ReaderEvent, ReaderKind } from "../src/events";
import { loadFixture } from "./fixture";

const timing = { settleMs: 1500, heartbeatMs: 15000, lostAfterMs: 10000 };

describe("Google Meet reader", () => {
  let events: ReaderEvent[];
  let reader: Reader;
  const of = <T extends ReaderKind["type"]>(type: T) =>
    events.map((e) => e.kind).filter((k): k is Extract<ReaderKind, { type: T }> => k.type === type);

  beforeEach(() => {
    events = [];
    loadFixture("meet/in-call.html");
    reader = new Reader(document, meet, (e) => events.push(e), timing);
  });

  it("meet_participants: the People panel gives everyone's name once, without (You) or the presentation row", () => {
    reader.tick(1000);
    expect(of("Participants")).toEqual([{ type: "Participants", names: ["Ada Lovelace", "Grace Hopper", "Sam Rivera"] }]);
    expect(events.every((e) => e.platform === "meet")).toBe(true);
  });

  it("meet_participants: with the People panel closed, names come from the video tiles", () => {
    document.querySelector('[aria-label="In call"]')!.remove();
    reader.tick(1000);
    expect(of("Participants")).toEqual([{ type: "Participants", names: ["Ada Lovelace", "Grace Hopper", "Sam Rivera"] }]);
  });

  it("meet_participants: someone joining and someone leaving each send the new list", () => {
    reader.tick(1000);
    document
      .querySelector('[role="list"]')!
      .insertAdjacentHTML("beforeend", `<div role="listitem" aria-label="Linus Pauling" data-participant-id="spaces/abc/devices/9"><span class="notranslate">Linus Pauling</span></div>`);
    reader.tick(2000);
    document.querySelectorAll('[role="listitem"][aria-label="Grace Hopper"]').forEach((el) => el.remove());
    reader.tick(3000);
    expect(of("Participants").map((p) => p.names)).toEqual([
      ["Ada Lovelace", "Grace Hopper", "Sam Rivera"],
      ["Ada Lovelace", "Grace Hopper", "Linus Pauling", "Sam Rivera"],
      ["Ada Lovelace", "Linus Pauling", "Sam Rivera"],
    ]);
  });

  it("meet_speaking: the speaking tile gives Speaking, and a new speaker gives another", () => {
    reader.tick(1000);
    const [ada, grace] = document.querySelectorAll(".tiles [data-participant-id]");
    ada.querySelector(".Oaajhc")!.className = "gjg47c";
    grace.querySelector(".gjg47c")!.className = "Oaajhc";
    reader.tick(1250);
    expect(of("Speaking")).toEqual([
      { type: "Speaking", name: "Ada Lovelace" },
      { type: "Speaking", name: "Grace Hopper" },
    ]);
  });

  it("meet_captions: finished lines and the live line each come once, as Meet rewrites the live line", () => {
    const live = () => document.querySelectorAll(".ygicle")[1];
    reader.tick(1000); // Ada's line is finished (not the last block): sent now
    live().textContent = "Thanks, let's start with the budget for";
    reader.tick(1400);
    live().textContent = "Thanks, let's start with the budget for Q3.";
    reader.tick(1800);
    reader.tick(2500);
    reader.tick(3400); // settled
    reader.tick(6000);
    expect(of("Caption")).toEqual([
      { type: "Caption", name: "Ada Lovelace", text: "Welcome everyone." },
      { type: "Caption", name: "Grace Hopper", text: "Thanks, let's start with the budget for Q3." },
    ]);
  });

  it("reports ok with participants and captions readable", () => {
    reader.tick(1000);
    expect(of("Status")).toEqual([{ type: "Status", readers: "ok", reason: "participants,captions" }]);
  });

  it("sends nothing from the lobby (VB-02)", () => {
    loadFixture("meet/lobby.html");
    reader.tick(1000);
    reader.tick(20_000);
    expect(events).toEqual([]);
  });
});
