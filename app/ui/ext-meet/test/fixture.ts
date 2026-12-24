import { readFileSync } from "node:fs";
import { resolve } from "node:path";

/** Loads a page fixture into the jsdom document. */
export function loadFixture(path: string): void {
  document.body.innerHTML = readFileSync(resolve(__dirname, "fixtures", path), "utf8");
}
