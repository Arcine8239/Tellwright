// @vitest-environment node
// Surfaces are also rendered to static markup in tests and tools with no window (the blocks, the dashboard).
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { Line } from "./Line";

describe("the line without a window", () => {
  it.each(["listening", "thinking", "idle"] as const)("%s renders to static markup", (state) => {
    expect(renderToStaticMarkup(<Line state={state} label="Listening" />)).toContain(`data-state="${state}"`);
  });
});
