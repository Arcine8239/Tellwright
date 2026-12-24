// @vitest-environment happy-dom
// Motion answers what the user did, once, and never in a window nobody sees or for someone who asked for less.
// The words are right at every moment of it.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "../i18n/locales/en/translation.json";
import { Block } from "./Block";
import { Roll, Rows, useEntrance } from "./motion";
import type { BlockHostActions } from "./types";

vi.mock("./blocks.css", () => ({}));
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const actions: BlockHostActions = { sendJob: vi.fn(), openUrl: vi.fn(), copyText: vi.fn(), revealFile: vi.fn() };
const NOW = Date.parse("2026-12-24T10:00:00Z");

let root: Root;
let el: HTMLDivElement;
let hidden = false;
let calm = false;
/** Every element a script moved, with its first frame. */
let moved: { el: HTMLElement; from: Keyframe; done: () => void }[];

const draw = (node: React.ReactNode) => act(() => root.render(node));
const setHidden = (on: boolean) =>
  act(() => {
    hidden = on;
    document.dispatchEvent(new Event("visibilitychange"));
  });

beforeAll(async () => {
  await i18n.use(initReactI18next).init({ lng: "en", resources: { en: { translation: en } }, interpolation: { escapeValue: false } });
});
beforeEach(() => {
  vi.useFakeTimers({ now: NOW });
  hidden = calm = false;
  moved = [];
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => (hidden ? "hidden" : "visible") });
  window.matchMedia = ((q: string) => ({ matches: calm && q.includes("reduce"), addEventListener() {}, removeEventListener() {} })) as never;
  // The test DOM has no animations of its own: keep what was asked for, and let the test end it.
  HTMLElement.prototype.animate = function (this: HTMLElement, frames: Keyframe[]) {
    const a = { onfinish: null as null | (() => void), oncancel: null };
    moved.push({ el: this, from: frames[0]!, done: () => a.onfinish?.() });
    return a;
  } as never;
  el = document.createElement("div");
  document.body.append(el);
  root = createRoot(el);
});
afterEach(() => {
  act(() => root.unmount());
  el.remove();
  delete (HTMLElement.prototype as { animate?: unknown }).animate;
  vi.useRealTimers();
});

describe("Roll", () => {
  const ended = (name: string) => {
    const digit = el.querySelector(".is-new b")!;
    // Both spellings: React listens for the prefixed one in a DOM with no AnimationEvent.
    for (const type of ["animationend", "webkitAnimationEnd"]) {
      act(() => void digit.dispatchEvent(Object.assign(new Event(type, { bubbles: true }), { animationName: name })));
    }
  };
  it("is plain text until it changes, rolls the digits that did, and is plain text again", () => {
    draw(<Roll text="4:59" />);
    expect(el.innerHTML).toBe("4:59");
    draw(<Roll text="4:58" />);
    expect(el.querySelector(".wb-roll-text")!.textContent).toBe("4:58");
    expect(el.querySelector(".wb-roll-cells")!.getAttribute("aria-hidden")).toBe("true");
    expect(el.querySelectorAll(".is-new")).toHaveLength(1);
    expect(el.querySelector(".is-new")!.textContent).toBe("98");
    // The old digit leaves first; the roll is over only when the new one has landed.
    ended("wb-roll-out");
    expect(el.querySelector(".wb-roll")).not.toBeNull();
    ended("wb-roll-in");
    expect(el.innerHTML).toBe("4:58");
  });
  it("a second change during the first starts from the digits that are there", () => {
    draw(<Roll text="1" />);
    draw(<Roll text="2" />);
    draw(<Roll text="3" />);
    expect(el.querySelector(".wb-roll-text")!.textContent).toBe("3");
    expect(el.querySelector(".is-new i")!.textContent).toBe("2");
  });
  it.each([["a hidden window", () => (hidden = true)], ["less motion", () => (calm = true)]])("with %s the new number is just there", (_n, set) => {
    set();
    draw(<Roll text="7" />);
    draw(<Roll text="8" />);
    expect(el.innerHTML).toBe("8");
  });
  it("words don't roll", () => {
    draw(<Roll text="Open" />);
    draw(<Roll text="Shut" />);
    expect(el.innerHTML).toBe("Shut");
  });
});

describe("Rows", () => {
  const list = (keys: string[], ticked?: Set<string>) => (
    <Rows order={keys} ticked={ticked}>
      {keys.map((k) => (
        <li key={k} data-row={k}>
          <input type="checkbox" id={k} /> {k}
        </li>
      ))}
    </Rows>
  );
  const names = () => moved.map((m) => m.el.dataset.row);

  it("the first drawing moves nothing", () => {
    draw(list(["a", "b"]));
    expect(moved).toEqual([]);
  });
  it("a new row springs in, and only it", () => {
    draw(list(["a", "b"]));
    draw(list(["a", "b", "c"]));
    expect(names()).toEqual(["c"]);
    expect(moved[0]!.from.opacity).toBe(0);
  });
  it("a row that leaves is gone from the list at once; its picture folds away and is taken down", () => {
    draw(list(["a", "b"]));
    draw(list(["a"], new Set(["b"])));
    const ghost = el.querySelector<HTMLElement>("[data-gone]")!;
    expect(ghost.dataset.row).toBe("b");
    expect(ghost.getAttribute("aria-hidden")).toBe("true");
    expect(ghost.hasAttribute("inert")).toBe(true);
    expect(ghost.querySelector("[id]")).toBeNull();
    expect(ghost.querySelector("input")!.checked).toBe(true);
    moved[moved.length - 1]!.done();
    expect(el.querySelectorAll("li")).toHaveLength(1);
  });
  it("a row that changed place slides from where it was", () => {
    // The test DOM lays nothing out, so a row's place is its index times ten.
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      const top = this.dataset.row ? [...this.parentElement!.children].indexOf(this) * 10 : 0;
      return { left: 0, top, width: 100, height: 10 } as DOMRect;
    });
    draw(list(["a", "b"]));
    draw(list(["b", "a"]));
    expect(moved.map((m) => [m.el.dataset.row, m.from.transform])).toEqual([["b", "translate(0px, 10px)"], ["a", "translate(0px, -10px)"]]);
    vi.restoreAllMocks();
  });
  it.each([["a hidden window", () => (hidden = true)], ["less motion", () => (calm = true)]])("with %s nothing moves and nothing is left behind", (_n, set) => {
    draw(list(["a", "b"]));
    set();
    draw(list(["b", "c"]));
    expect(moved).toEqual([]);
    expect([...el.querySelectorAll("li")].map((li) => li.dataset.row)).toEqual(["b", "c"]);
  });
  it("ticking a checklist's item strikes it where it stands: the words stay, nothing jumps", () => {
    const items = (done: boolean) => ({ items: [{ text: "Bins", done }, { text: "Milk", done: false }] });
    draw(<Block type="checklist" fields={items(false)} variant="app" actions={actions} onChange={() => {}} />);
    draw(<Block type="checklist" fields={items(true)} variant="app" actions={actions} onChange={() => {}} />);
    expect(el.querySelectorAll("li")).toHaveLength(2);
    expect(el.querySelector("input")!.checked).toBe(true);
    expect(moved.filter((m) => m.el.dataset.row)).toEqual([]);
  });
});

describe("the first look", () => {
  const Card = ({ id }: { id: string }) => <p data-enter={useEntrance(id) || undefined} />;
  const entering = () => el.querySelector("[data-enter]") !== null;
  it("happens once a session, and ends by itself", () => {
    draw(<Card id="once" />);
    expect(entering()).toBe(true);
    act(() => void vi.advanceTimersByTime(1500));
    expect(entering()).toBe(false);
    draw(null);
    draw(<Card id="once" />);
    expect(entering()).toBe(false);
  });
  it.each([["a hidden window", () => (hidden = true)], ["less motion", () => (calm = true)]])("not with %s", (name, set) => {
    set();
    draw(<Card id={name} />);
    expect(entering()).toBe(false);
  });
});

describe("a clock", () => {
  const timer = (seconds: number) => (
    <Block type="timer" fields={{ label: "Tea", seconds, started_at: new Date(NOW).toISOString() }} variant="app" actions={actions} onChange={() => {}} />
  );
  const reading = () => {
    const at = el.querySelector('[role="timer"]')!;
    return (at.querySelector(".wb-roll-text") ?? at).textContent;
  };
  const pass = (ms: number) => act(() => void vi.advanceTimersByTime(ms));

  it("is drawn once a second while it runs in a window you can see", () => {
    draw(timer(600));
    expect(reading()).toBe("10:00");
    pass(3010);
    expect(reading()).toBe("9:57");
  });
  it("in a hidden window it keeps one wake-up, for its end, and draws nothing until then", () => {
    draw(timer(600));
    pass(1500); // past its entrance
    setHidden(true);
    expect(vi.getTimerCount()).toBe(1);
    pass(300_000);
    expect(reading()).toBe("9:59");
    pass(298_510);
    expect(reading()).toBe("Time's up");
  });
  it("shows the present the moment you come back", () => {
    draw(timer(600));
    setHidden(true);
    pass(60_000);
    setHidden(false);
    expect(reading()).toBe("9:00");
  });
  it("a block with nothing to count runs no timer at all in a hidden window", () => {
    draw(<Block type="text" fields={{ body: "Hello" }} variant="app" actions={actions} onChange={() => {}} />);
    pass(1500);
    setHidden(true);
    expect(vi.getTimerCount()).toBe(0);
  });
  it("stops its timers when it is taken away", () => {
    draw(timer(600));
    draw(null);
    expect(vi.getTimerCount()).toBe(0);
  });
});
