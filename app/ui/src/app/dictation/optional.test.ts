import { expect, test } from "vitest";
import { isMissingCommand } from "./optional";

test("Tauri's unknown-command error reads as a command the core hasn't shipped", () => {
  expect(isMissingCommand("command docs_dir_get not found")).toBe(true);
  expect(isMissingCommand(new Error("Command docs_dir_get not found"))).toBe(true);
  expect(isMissingCommand("disk not ready")).toBe(false);
  expect(isMissingCommand("file not found: C:/notes")).toBe(false);
});
