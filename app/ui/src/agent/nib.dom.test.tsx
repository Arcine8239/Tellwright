// @vitest-environment happy-dom
// The agent's nib: each mood draws its own extras, and it sways only when a beat arrives.
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, test } from "vitest";
import { Character } from "./Character";
import { moodOf, type Mood } from "./mood";
import type { AgentState } from "./state";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const EXTRAS = ["nib__line", "nib__blot", "nib__cap", "nib__snore", "nib__flourish", "nib__drops"];

function mount() {
  const el = document.body.appendChild(document.createElement("div"));
  const root = createRoot(el);
  return {
    show: (node: ReactNode) => act(() => root.render(node)),
    svg: () => el.querySelector("svg")!,
    done: () => {
      act(() => root.unmount());
      el.remove();
    },
  };
}

test.each<[Mood, string[]]>([
  ["idle", []],
  ["ask", []],
  ["talk", []],
  ["nod", []],
  ["work", ["nib__line"]],
  ["oops", ["nib__blot"]],
  ["sleep", ["nib__cap", "nib__snore"]],
  ["happy", ["nib__flourish", "nib__drops"]],
])("%s draws only its own extras", (mood, expected) => {
  const nib = mount();
  nib.show(<Character mood={mood} />);
  expect(nib.svg().getAttribute("data-mood")).toBe(mood);
  expect(EXTRAS.filter((c) => nib.svg().querySelector(`.${c}`))).toEqual(expected);
  nib.done();
});

test("each blink is a new beat; a blink that ends is not", () => {
  const nib = mount();
  const beat = () => nib.svg().getAttribute("data-beat");
  nib.show(<Character mood="idle" />);
  expect(beat()).toBe("b");
  nib.show(<Character mood="idle" blinking />);
  expect(beat()).toBe("a");
  nib.show(<Character mood="idle" blinking={false} />);
  expect(beat()).toBe("a");
  nib.show(<Character mood="idle" blinking />);
  expect(beat()).toBe("b");
  nib.done();
});

test("the mouth opens with the microphone only while it listens, and never past its range", () => {
  const nib = mount();
  const mouth = () => nib.svg().style.getPropertyValue("--nib-mouth");
  nib.show(<Character mood="talk" level={0.5} />);
  expect(Number(mouth())).toBeCloseTo(1.7);
  nib.show(<Character mood="talk" level={9} />);
  expect(Number(mouth())).toBeCloseTo(2.4);
  nib.show(<Character mood="idle" level={1} />);
  expect(Number(mouth())).toBe(1);
  nib.done();
});

test("listening shows over everything but an error", () => {
  const at = (state: string) => ({ state, badge: 1, detail: null }) as AgentState;
  expect(moodOf(at("idle"), { listening: true, asleep: true })).toBe("talk");
  expect(moodOf(at("waiting"), { listening: true })).toBe("talk");
  expect(moodOf(at("error"), { listening: true })).toBe("oops");
});
