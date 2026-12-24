import { describe, expect, it } from "vitest";
import { events } from "@/bindings";
import generated from "../../../core/bindings/features.json";
import { FEATURE_COMMANDS, ipc } from "./index";

describe("IPC contract", () => {
  it("bindings_expose_feature_commands", () => {
    // features.json (feature -> command -> Rust return type) is written by the Rust test from
    // app/core/src/ipc/<feature>.rs, so this list cannot drift from the core's feature files.
    const names = Object.fromEntries(
      Object.entries(generated).map(([feature, commands]) => [feature, Object.keys(commands)]),
    );
    expect(FEATURE_COMMANDS).toEqual(names);
    for (const feature of Object.keys(FEATURE_COMMANDS) as (keyof typeof ipc)[]) {
      for (const [name, fn] of Object.entries(ipc[feature])) {
        expect(typeof fn, `${feature}.${name}`).toBe("function");
      }
    }
    for (const event of [events.overlay, events.meeting, events.agent]) {
      expect(typeof event.listen).toBe("function");
    }
  });
});
