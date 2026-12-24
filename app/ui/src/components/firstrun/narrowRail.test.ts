// vc-hunt-L20: the main window opens 720 wide (utils.rs MAIN_WINDOW_SIZE) and the narrow layout,
// which dropped the step list, began at 760. At the window's own width the steps stay, in a rail as
// wide as the app's sidebar.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { expect, test } from "vitest";

const read = (path: string) => readFileSync(resolve(__dirname, path), "utf8").replace(/\r\n/g, "\n");
const css = read("firstrun.css").replace(/\/\*[\s\S]*?\*\//g, "");

/** The width the main window opens at, from the core. */
const opensAt = Number(/MAIN_WINDOW_SIZE: \(f64, f64\) = \((\d+)\.0,/.exec(read("../../../../core/src/utils.rs"))?.[1]);

/** The rules that apply at `width`: every max-width block at least that wide. */
const at = (width: number) =>
  [...css.matchAll(/@media \(max-width: (\d+)px\) \{((?:[^{}]*\{[^{}]*\})*)\s*\}/g)]
    .filter((m) => Number(m[1]) >= width)
    .map((m) => m[2])
    .join("\n");

test("the step list is there at the width the window opens at", () => {
  expect(opensAt).toBeGreaterThan(0);
  expect(at(opensAt)).not.toMatch(/\.fr-steps[^{}]*\{[^}]*display:\s*none/);
  expect(at(opensAt)).not.toMatch(/\.fr \{[^}]*flex-direction:\s*column/);
  expect(Number(/\.fr-path \{[^}]*width:\s*(\d+)px/.exec(at(opensAt))?.[1])).toBeLessThanOrEqual(210);
});
