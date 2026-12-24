// @vitest-environment jsdom
import { beforeEach, describe, expect, it } from "vitest";
import { cleanName, newWords, Reader, readCaptions, readParticipants, readSpeaking } from "../src/reader";
import type { SelectorTable } from "../src/selectors/table";
import type { ReaderEvent } from "../src/events";

// A toy table: the engine is tested here; the real Meet and Zoom tables are tested on fixtures.
const table: SelectorTable = {
  platform: "meet",
  inCall: ["[data-call]"],
  participant: { item: ["[data-missing]", "li.person"], name: [".n"] },
  speaking: { item: [".tile.talking"], name: [".n", ""] },
  caption: { region: ["#captions"], block: [".cap"], name: [".who"], text: [".said"] },
};

function page(html: string) {
  document.body.innerHTML = `<main data-call>${html}</main>`;
}

const people = `<ul><li class="person"><span class="n">Priya Shah</span></li><li class="person"><span class="n">Tom (Host)</span></li></ul>`;

describe("pure readers", () => {
  beforeEach(() => page(people));

  it("reads participant names with the first selector that matches, cleaned and sorted", () => {
    expect(readParticipants(document, table)).toEqual(["Priya Shah", "Tom"]);
  });

  it("reads no speaker when no tile is speaking", () => {
    expect(readSpeaking(document, table)).toBeNull();
  });

  it("reads the speaking tile's name, falling back to the tile's own text", () => {
    page(`<div class="tile talking">  Sam  </div>`);
    expect(readSpeaking(document, table)).toBe("Sam");
  });

  it("VB-11: skips a speaking tile with no name and takes the next one", () => {
    page(`<div class="tile talking"></div><div class="tile talking"><span class="n">Ana</span></div>`);
    expect(readSpeaking(document, { ...table, speaking: { item: [".tile.talking"], name: [".n"] } })).toBe("Ana");
  });

  it("reads caption blocks as name and text", () => {
    page(`<div id="captions"><div class="cap"><span class="who">Priya</span><span class="said">Hello there</span></div></div>`);
    expect(readCaptions(document, table).map(({ name, text }) => ({ name, text }))).toEqual([{ name: "Priya", text: "Hello there" }]);
  });
});

describe("cleanName", () => {
  it.each([
    ["Tom (Host)", "Tom"],
    ["Ana (Co-host)", "Ana"],
    ["Priya Shah (You)", "Priya Shah"],
    ["  Lee\n", "Lee"],
    ["Sam, Host", "Sam"],
    ["Ravi (Guest)", "Ravi"],
    ["Stan (Host, me)", "Stan"],
  ])("%j -> %j", (raw, clean) => {
    expect(cleanName(raw)).toBe(clean);
  });
});

describe("Reader", () => {
  let events: ReaderEvent[];
  let reader: Reader;
  const kinds = () => events.map((e) => e.kind);

  beforeEach(() => {
    events = [];
    page(people);
    reader = new Reader(document, table, (e) => events.push(e), { settleMs: 1500, heartbeatMs: 15000, lostAfterMs: 10000 });
  });

  it("emits participants on start and only again when the set changes (join and leave)", () => {
    reader.tick(1000);
    reader.tick(1200);
    document.querySelector("ul")!.insertAdjacentHTML("beforeend", `<li class="person"><span class="n">Zed</span></li>`);
    reader.tick(1400);
    document.querySelector("li.person")!.remove();
    reader.tick(1600);
    const lists = kinds().filter((k) => k.type === "Participants");
    expect(lists).toEqual([
      { type: "Participants", names: ["Priya Shah", "Tom"] },
      { type: "Participants", names: ["Priya Shah", "Tom", "Zed"] },
      { type: "Participants", names: ["Tom", "Zed"] },
    ]);
    expect(events[0].t_ms).toBe(1000);
    expect(events[0].platform).toBe("meet");
  });

  it("emits Speaking once per change of speaker, not while the same person keeps talking", () => {
    page(`${people}<div class="tile talking"><span class="n">Priya Shah</span></div>`);
    reader.tick(1000);
    reader.tick(1300);
    document.querySelector(".tile")!.classList.remove("talking");
    reader.tick(1600);
    page(`${people}<div class="tile talking"><span class="n">Tom (Host)</span></div>`);
    reader.tick(1900);
    expect(kinds().filter((k) => k.type === "Speaking")).toEqual([
      { type: "Speaking", name: "Priya Shah" },
      { type: "Speaking", name: "Tom" },
    ]);
  });

  it("debounces a caption line the page keeps rewriting: one event once it settles", () => {
    page(`${people}<div id="captions"><div class="cap"><span class="who">Priya</span><span class="said">So the</span></div></div>`);
    const said = () => document.querySelector(".said")!;
    reader.tick(1000);
    said().textContent = "So the budget";
    reader.tick(1500);
    said().textContent = "So the budget is fine.";
    reader.tick(2000);
    reader.tick(3000);
    expect(kinds().filter((k) => k.type === "Caption")).toEqual([]);
    reader.tick(3600);
    reader.tick(5000);
    expect(kinds().filter((k) => k.type === "Caption")).toEqual([{ type: "Caption", name: "Priya", text: "So the budget is fine." }]);
  });

  it("emits a caption as soon as the next block starts, and only the new words when a block keeps growing", () => {
    page(`${people}<div id="captions"><div class="cap"><span class="who">Priya</span><span class="said">First point.</span></div></div>`);
    reader.tick(1000);
    reader.tick(3000); // settled: "First point."
    document.querySelector(".said")!.textContent = "First point. Second point.";
    reader.tick(3200);
    document
      .querySelector("#captions")!
      .insertAdjacentHTML("beforeend", `<div class="cap"><span class="who">Tom</span><span class="said">Agreed</span></div>`);
    reader.tick(3400); // Priya's block is no longer the last: flush it now
    expect(kinds().filter((k) => k.type === "Caption")).toEqual([
      { type: "Caption", name: "Priya", text: "First point." },
      { type: "Caption", name: "Priya", text: "Second point." },
    ]);
  });

  it("flushes a pending caption when its block disappears", () => {
    page(`${people}<div id="captions"><div class="cap"><span class="who">Priya</span><span class="said">Bye all</span></div></div>`);
    reader.tick(1000);
    document.querySelector(".cap")!.remove();
    reader.tick(1100);
    expect(kinds().filter((k) => k.type === "Caption")).toEqual([{ type: "Caption", name: "Priya", text: "Bye all" }]);
  });

  it("sends Status ok on start, naming what it can read, and repeats it as a heartbeat", () => {
    reader.tick(1000);
    reader.tick(10000);
    reader.tick(16000);
    expect(kinds().filter((k) => k.type === "Status")).toEqual([
      { type: "Status", readers: "ok", reason: "participants" },
      { type: "Status", readers: "ok", reason: "participants" },
    ]);
  });

  it("sends Status lost when the call page is up but nothing matches for a while (markup changed)", () => {
    page(`<div>new markup nobody knows</div>`);
    reader.tick(1000);
    reader.tick(5000);
    expect(kinds().filter((k) => k.type === "Status")).toEqual([]);
    reader.tick(11000);
    expect(kinds().filter((k) => k.type === "Status")).toEqual([{ type: "Status", readers: "lost", reason: "no-match" }]);
    page(people);
    reader.tick(11500);
    expect(kinds().filter((k) => k.type === "Status").pop()).toEqual({ type: "Status", readers: "ok", reason: "participants" });
  });

  it("VB-02: sends nothing at all from a tab that was never in a call (home, lobby), even after 30 s", () => {
    document.body.innerHTML = `<div>lobby</div>`;
    for (let t = 1000; t <= 40_000; t += 1000) reader.tick(t);
    expect(events).toEqual([]);
  });

  it("VB-02: sends exactly one lost not-in-call when the user leaves the call, then nothing", () => {
    reader.tick(1000);
    document.body.innerHTML = `<div>You left the meeting</div>`;
    for (let t = 2000; t <= 40_000; t += 1000) reader.tick(t);
    const statuses = kinds().filter((k) => k.type === "Status");
    expect(statuses).toEqual([
      { type: "Status", readers: "ok", reason: "participants" },
      { type: "Status", readers: "lost", reason: "not-in-call" },
    ]);
    expect(events[events.length - 1].t_ms).toBe(2000);
  });

  it("VB-03: rejoining with the same people sends the roster again", () => {
    reader.tick(1000);
    document.body.innerHTML = `<div>You left the meeting</div>`;
    reader.tick(2000);
    page(people);
    reader.tick(3000);
    expect(kinds().filter((k) => k.type === "Participants")).toHaveLength(2);
  });

  it("VB-03: resends the roster with the heartbeat, so a meeting started later still gets it", () => {
    reader.tick(1000);
    reader.tick(10_000);
    reader.tick(16_000);
    expect(events.filter((e) => e.kind.type === "Participants").map((e) => e.t_ms)).toEqual([1000, 16_000]);
  });

  it("VB-01: flushes the old speaker's words when the page reuses a caption line for someone else", () => {
    page(`${people}<div id="captions"><div class="cap"><span class="who">Priya</span><span class="said">Over to you</span></div></div>`);
    reader.tick(1000);
    document.querySelector(".who")!.textContent = "Tom";
    document.querySelector(".said")!.textContent = "Thanks Priya";
    reader.tick(1200);
    reader.tick(3000);
    expect(kinds().filter((k) => k.type === "Caption")).toEqual([
      { type: "Caption", name: "Priya", text: "Over to you" },
      { type: "Caption", name: "Tom", text: "Thanks Priya" },
    ]);
  });
});

describe("selector table features", () => {
  it("reads a name from an attribute with @attr", () => {
    const t: SelectorTable = { ...table, participant: { item: ["[role=listitem]"], name: ["@aria-label"] } };
    page(`<div role="listitem" aria-label="Ada Lovelace">ignored text</div>`);
    expect(readParticipants(document, t)).toEqual(["Ada Lovelace"]);
  });

  it("drops device and space ids that are not names", () => {
    const t: SelectorTable = { ...table, participant: { item: ["[data-pid]"], name: ["@data-pid"] } };
    page(`<i data-pid="spaces/x/devices/1"></i><i data-pid="Google Participant (abc)"></i><i data-pid="Ana"></i>`);
    expect(readParticipants(document, t)).toEqual(["Ana"]);
  });

  it("takes the speaking tile from an indicator inside it (speaking.within)", () => {
    const t: SelectorTable = { ...table, speaking: { item: [".dot-on"], name: [".n"], within: "[data-tile]" } };
    page(`<div data-tile><span class="n">Ada</span><div><b class="dot-on"></b></div></div>`);
    expect(readSpeaking(document, t)).toBe("Ada");
  });

  it("names a caption with no name by its avatar, from the participant list (Zoom)", () => {
    const t: SelectorTable = {
      ...table,
      participant: { item: ["li.person"], name: [".n"], avatar: ["img"] },
      caption: { region: ["#captions"], block: [".cap"], name: [".who"], text: [".said"], avatar: ["img"] },
    };
    page(
      `<ul><li class="person"><img src="https://x/ada.png"><span class="n">Ada</span></li></ul>` +
        `<div id="captions"><div class="cap"><img src="https://x/ada.png"><span class="said">Hello</span></div></div>`,
    );
    const events: ReaderEvent[] = [];
    const r = new Reader(document, t, (e) => events.push(e), { settleMs: 1000, heartbeatMs: 15000, lostAfterMs: 10000 });
    r.tick(0);
    // The panel closes: the avatar is remembered.
    document.querySelector("ul")!.remove();
    document.querySelector(".said")!.textContent = "Hello all";
    r.tick(100);
    r.tick(2000);
    expect(events.map((e) => e.kind).filter((k) => k.type === "Caption")).toEqual([{ type: "Caption", name: "Ada", text: "Hello all" }]);
  });

  it("VB-04: leaves a caption unnamed when two people share the same avatar", () => {
    const t: SelectorTable = {
      ...table,
      participant: { item: ["li.person"], name: [".n"], avatar: ["img"] },
      caption: { region: ["#captions"], block: [".cap"], name: [".who"], text: [".said"], avatar: ["img"] },
    };
    page(
      `<ul><li class="person"><img src="https://x/default.png"><span class="n">Ada</span></li>` +
        `<li class="person"><img src="https://x/default.png"><span class="n">Bo</span></li></ul>` +
        `<div id="captions"><div class="cap"><img src="https://x/default.png"><span class="said">Hello</span></div></div>`,
    );
    const events: ReaderEvent[] = [];
    const r = new Reader(document, t, (e) => events.push(e), { settleMs: 1000, heartbeatMs: 15000, lostAfterMs: 10000 });
    r.tick(0);
    r.tick(2000);
    expect(events.map((e) => e.kind).filter((k) => k.type === "Caption")).toEqual([{ type: "Caption", name: "", text: "Hello" }]);
  });

  it("vb-n4: leaving a call forgets its avatars, so the next call names its own people", () => {
    const t: SelectorTable = {
      ...table,
      participant: { item: ["li.person"], name: [".n"], avatar: ["img"] },
      caption: { region: ["#captions"], block: [".cap"], name: [".who"], text: [".said"], avatar: ["img"] },
    };
    page(`<ul><li class="person"><img src="https://x/default.png"><span class="n">Tom</span></li></ul>`);
    const events: ReaderEvent[] = [];
    const r = new Reader(document, t, (e) => events.push(e), { settleMs: 1000, heartbeatMs: 15000, lostAfterMs: 10000 });
    r.tick(0);
    document.body.innerHTML = `<div>You left the meeting</div>`;
    r.tick(1000);
    // Another call: Ann has the same default avatar Tom had.
    page(
      `<ul><li class="person"><img src="https://x/default.png"><span class="n">Ann</span></li></ul>` +
        `<div id="captions"><div class="cap"><img src="https://x/default.png"><span class="said">Hi all</span></div></div>`,
    );
    r.tick(2000);
    r.tick(4000);
    expect(events.map((e) => e.kind).filter((k) => k.type === "Caption")).toEqual([{ type: "Caption", name: "Ann", text: "Hi all" }]);
  });

  it("vb-n3: a caption whose name resolves mid-line is sent once, named", () => {
    const t: SelectorTable = {
      ...table,
      participant: { item: ["li.person"], name: [".n"], avatar: ["img"] },
      caption: { region: ["#captions"], block: [".cap"], name: [".who"], text: [".said"], avatar: ["img"] },
    };
    // Zoom: the avatar is not in the participant list yet, so the line has no name.
    page(`<div id="captions"><div class="cap"><img src="https://x/ada.png"><span class="said">Hello</span></div></div>`);
    const events: ReaderEvent[] = [];
    const r = new Reader(document, t, (e) => events.push(e), { settleMs: 1000, heartbeatMs: 15000, lostAfterMs: 10000 });
    r.tick(0);
    document.querySelector("main")!.insertAdjacentHTML(
      "afterbegin",
      `<ul><li class="person"><img src="https://x/ada.png"><span class="n">Ada</span></li></ul>`,
    );
    document.querySelector(".said")!.textContent = "Hello all";
    r.tick(100);
    r.tick(2000);
    expect(events.map((e) => e.kind).filter((k) => k.type === "Caption")).toEqual([{ type: "Caption", name: "Ada", text: "Hello all" }]);
  });

  it("vb-n3: a line keeps its name when the name drops out for a moment", () => {
    page(`<div id="captions"><div class="cap"><span class="who">Ada</span><span class="said">Hello</span></div></div>`);
    const events: ReaderEvent[] = [];
    const r = new Reader(document, table, (e) => events.push(e), { settleMs: 1000, heartbeatMs: 15000, lostAfterMs: 10000 });
    r.tick(0);
    document.querySelector(".who")!.textContent = "";
    document.querySelector(".said")!.textContent = "Hello all";
    r.tick(100);
    r.tick(2000);
    expect(events.map((e) => e.kind).filter((k) => k.type === "Caption")).toEqual([{ type: "Caption", name: "Ada", text: "Hello all" }]);
  });

  it("does nothing in a frame that defers to an inner call frame (deferTo)", () => {
    const t: SelectorTable = { ...table, deferTo: ["iframe#webclient"] };
    document.body.innerHTML = `<iframe id="webclient"></iframe>`;
    const events: ReaderEvent[] = [];
    new Reader(document, t, (e) => events.push(e)).tick(1000);
    expect(events).toEqual([]);
  });
});

describe("caption rewrites", () => {
  let events: ReaderEvent[];
  let reader: Reader;
  const captions = () => events.map((e) => e.kind).filter((k) => k.type === "Caption");
  const said = () => document.querySelector(".said")!;

  beforeEach(() => {
    events = [];
    page(`<div id="captions"><div class="cap"><span class="who">Priya</span><span class="said">So the budge</span></div></div>`);
    reader = new Reader(document, table, (e) => events.push(e), { settleMs: 1000, heartbeatMs: 15000, lostAfterMs: 10000 });
    reader.tick(0);
    reader.tick(1000); // settled and sent: "So the budge"
  });

  it("sends only the new words when the page corrects words it already showed", () => {
    said().textContent = "So the budget is fine";
    reader.tick(1100);
    reader.tick(2200);
    expect(captions()).toEqual([
      { type: "Caption", name: "Priya", text: "So the budge" },
      { type: "Caption", name: "Priya", text: "is fine" },
    ]);
  });

  it("does not resend a finished line the page corrects later", () => {
    said().textContent = "So the budget";
    document
      .querySelector("#captions")!
      .insertAdjacentHTML("beforeend", `<div class="cap"><span class="who">Tom</span><span class="said">Yes</span></div>`);
    reader.tick(1100);
    expect(captions()).toEqual([{ type: "Caption", name: "Priya", text: "So the budge" }]);
  });

  it("VB-01: keeps every new word when the page cuts the start off a line that also grew", () => {
    said().textContent = "So the budget is fine now";
    reader.tick(1100);
    reader.tick(2200); // sent "is fine now"
    said().textContent = "budget is fine now and hiring is next";
    reader.tick(2300);
    reader.tick(3400);
    expect(captions().pop()).toEqual({ type: "Caption", name: "Priya", text: "and hiring is next" });
  });

  it("VB-01: sends a whole new sentence when the page reuses a line for new words", () => {
    said().textContent = "Yes we can";
    reader.tick(1100);
    reader.tick(2200);
    expect(captions().pop()).toEqual({ type: "Caption", name: "Priya", text: "Yes we can" });
  });

  it("sends only the new words after the page cuts the start off a long turn", () => {
    const long = Array.from({ length: 80 }, (_, i) => `w${i}`).join(" ");
    said().textContent = long;
    reader.tick(1100);
    reader.tick(2200); // sent the 80 words (after the first three)
    said().textContent = `${long.split(" ").slice(60).join(" ")} brand new words`;
    reader.tick(2300);
    reader.tick(3400);
    expect(captions().pop()).toEqual({ type: "Caption", name: "Priya", text: "brand new words" });
  });
});

describe("newWords (vb-n1)", () => {
  it("a corrected line that shares one word with its own start sends only the words past it", () => {
    expect(newWords("we can do it we", "we could do it we can")).toBe("can");
  });

  it("a reused line that starts with the same word keeps every word", () => {
    expect(newWords("I think so", "I will send it today")).toBe("I will send it today");
  });

  it("still matches a cut start of two words or more", () => {
    expect(newWords("so the budget is fine", "is fine and hiring")).toBe("and hiring");
  });
});
