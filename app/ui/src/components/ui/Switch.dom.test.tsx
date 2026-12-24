// @vitest-environment happy-dom
// vc-hunt-M25: the settings switch is a switch to assistive tech, and its on/off state is in the
// accessibility tree (not only in the track's colour).
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test } from "vitest";
import { Switch } from "./Switch";

let host: HTMLDivElement;
let root: Root | null = null;
beforeAll(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
});
beforeEach(() => {
  host = document.createElement("div");
  document.body.appendChild(host);
});
afterEach(async () => {
  await act(async () => root?.unmount());
  root = null;
  host.remove();
});

const render = async (checked: boolean, onChange: (v: boolean) => void = () => {}) => {
  root ??= createRoot(host);
  await act(async () => root!.render(<Switch checked={checked} onChange={onChange} ariaLabel="Start hidden" />));
  return host.querySelector('[role="switch"]') as HTMLInputElement;
};

test("the switch has role=switch, a name, and its checked state", async () => {
  const off = await render(false);
  expect(off).not.toBeNull();
  expect(off.getAttribute("aria-label")).toBe("Start hidden");
  // A native checkbox with role=switch exposes its checked state as aria-checked.
  expect(off.type).toBe("checkbox");
  expect(off.checked).toBe(false);
  const on = await render(true);
  expect(on.checked).toBe(true);
});

test("clicking the switch asks for the other state", async () => {
  const seen: boolean[] = [];
  const sw = await render(false, (v) => seen.push(v));
  await act(async () => sw.click());
  expect(seen).toEqual([true]);
});
