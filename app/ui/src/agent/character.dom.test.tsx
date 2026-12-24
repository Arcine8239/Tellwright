// @vitest-environment happy-dom
// Daylight: the floating icon is a character. Its mood comes only from the agent's real state.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, test, vi } from "vitest";
import "@/i18n";
import { AgentIcon } from "./Icon";
import { finished, moodOf } from "./mood";
import type { AgentState } from "./state";

const at = (state: string, extra: Record<string, unknown> = {}) => ({ state, badge: 0, detail: null, ...extra }) as AgentState;
const parts = (asks: number, paused: number, unopened: number) => ({ parts: { asks, paused, unopened }, badge: asks + paused + unopened });

test("the mood follows the state", () => {
  expect(moodOf(at("idle"), {})).toBe("idle");
  expect(moodOf(at("idle"), { asleep: true })).toBe("sleep");
  expect(moodOf(at("busy"), { asleep: true })).toBe("work");
  expect(moodOf(at("waiting", parts(1, 0, 0)), {})).toBe("ask");
  expect(moodOf(at("waiting", parts(0, 0, 2)), {})).toBe("idle");
  expect(moodOf(at("error"), { cheering: true })).toBe("oops");
  expect(moodOf(at("error", { unreachable: true }), {})).toBe("oops");
  expect(moodOf(at("idle"), { cheering: true })).toBe("happy");
  expect(moodOf(at("idle"), { shaking: true })).toBe("oops");
});

test("it cheers only when a job has finished", () => {
  expect(finished(null, at("idle"))).toBe(false);
  expect(finished(at("busy"), at("idle"))).toBe(true);
  expect(finished(at("busy", parts(0, 0, 0)), at("idle", parts(0, 0, 0)))).toBe(false);
  expect(finished(at("busy", parts(0, 0, 0)), at("waiting", parts(0, 0, 1)))).toBe(true);
  expect(finished(at("busy"), at("error"))).toBe(false);
});

test("a click toggles, a double click opens the current chat, a drag does neither", () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const el = document.body.appendChild(document.createElement("div"));
  const root = createRoot(el);
  const toggle = vi.fn();
  const openCurrent = vi.fn();
  const drag = vi.fn();
  act(() => root.render(<AgentIcon agent={at("idle")} open={false} onToggle={toggle} onOpenCurrent={openCurrent} onDragStart={drag} />));
  const button = el.querySelector("button")!;
  const fire = (type: string, init: Record<string, unknown>) =>
    act(() => void button.dispatchEvent(Object.assign(new MouseEvent(type, { bubbles: true, ...init }), init)));

  fire("click", { detail: 1 });
  fire("click", { detail: 2 });
  fire("dblclick", { detail: 2 });
  expect(toggle).toHaveBeenCalledTimes(1);
  expect(openCurrent).toHaveBeenCalledTimes(1);

  fire("pointerdown", { button: 0, buttons: 1, screenX: 10, screenY: 10 });
  fire("pointermove", { buttons: 1, screenX: 13, screenY: 10 });
  expect(drag).not.toHaveBeenCalled();
  fire("pointermove", { buttons: 1, screenX: 30, screenY: 10 });
  fire("pointermove", { buttons: 1, screenX: 50, screenY: 10 });
  fire("click", { detail: 1 });
  expect(drag).toHaveBeenCalledTimes(1);
  expect(toggle).toHaveBeenCalledTimes(1);

  act(() => root.unmount());
  el.remove();
});

test("dragging it trails ink dots until the button is let go", () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const el = document.body.appendChild(document.createElement("div"));
  const root = createRoot(el);
  act(() => root.render(<AgentIcon agent={at("idle")} open={false} onToggle={() => {}} onDragStart={() => {}} />));
  const fire = (type: string, init: Record<string, unknown>) =>
    act(() => void el.querySelector("button")!.dispatchEvent(Object.assign(new MouseEvent(type, { bubbles: true, ...init }), init)));
  const dots = () => el.querySelector(".agent-icon__dots");
  const drag = () => {
    fire("pointerdown", { button: 0, screenX: 0, screenY: 0 });
    fire("pointermove", { buttons: 1, screenX: 40, screenY: 0 });
  };

  expect(dots()).toBeNull();
  drag();
  expect(dots()).not.toBeNull();
  fire("pointerup", { button: 0 });
  expect(dots()).toBeNull();
  // The release can happen while the core is still carrying the window: a move with no button ends it too.
  drag();
  fire("pointermove", { buttons: 0, screenX: 40, screenY: 0 });
  expect(dots()).toBeNull();
  act(() => root.unmount());
  el.remove();
});
