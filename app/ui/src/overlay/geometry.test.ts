import { expect, test } from "vitest";
import { highlightBox, toPhysical, reachBox } from "./geometry";

const RECT = { x: 300, y: 500, width: 800, height: 120 };

test("window sized to the rect: highlight fills it, no screen offset used", () => {
  const win = { dpr: 2, innerWidth: 400, innerHeight: 60, screenX: 9999, screenY: 9999 };
  expect(highlightBox(RECT, win)).toEqual({ left: 0, top: 0, width: 400, height: 60 });
});

test("larger window: highlight is offset by the window's screen position", () => {
  const win = { dpr: 2, innerWidth: 1920, innerHeight: 1080, screenX: 100, screenY: 50 };
  expect(highlightBox(RECT, win)).toEqual({ left: 50, top: 200, width: 400, height: 60 });
});

test("rects go to the core in physical px", () => {
  expect(toPhysical({ left: 10.4, top: 20, width: 30, height: 40 }, 1.5)).toEqual({ x: 16, y: 30, width: 45, height: 60 });
});

// The glide-in as wo-glide-in starts it: scale 0.7 about the card's bottom centre, 26 px low.
test("a button in a card gliding in takes clicks from where it is drawn to where it will settle", () => {
  // Settled: the card at 100,100 of 400x200, a button at 300,250 of 100x30. Origin 200px 200px.
  const card = { left: 100 + 200 * 0.3, top: 100 + 200 * 0.3 + 26, width: 280, height: 140 };
  const drawn = { left: card.left + 200 * 0.7, top: card.top + 150 * 0.7, width: 70, height: 21 };
  const box = reachBox(drawn, card, "matrix(0.7, 0, 0, 0.7, 0, 26)", "200px 200px");
  expect(box.left).toBeCloseTo(300);
  expect(box.top).toBeCloseTo(250);
  expect(box.left + box.width).toBeCloseTo(400);
  expect(box.top + box.height).toBeCloseTo(drawn.top + drawn.height);
});

test("a still card's button takes clicks where it is", () => {
  const drawn = { left: 10, top: 20, width: 30, height: 40 };
  expect(reachBox(drawn, drawn, "none", "0px 0px")).toEqual(drawn);
  expect(reachBox(drawn, drawn, "", "")).toEqual(drawn);
});
