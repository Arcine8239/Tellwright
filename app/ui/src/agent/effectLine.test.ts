// #11 live test F2 (orchestrator, CoS): an ask read "Wants to: Wants to: …" and showed its raw JSON
// arguments three times (title, body, code). The effect line is said once, without the arguments;
// they live in the detail (shown whole, or behind Show all, which gates Allow: vf-63).
import { describe, expect, test } from "vitest";
import { effectLine } from "./effectLine";

describe("effectLine", () => {
  test("the core's own \"Wants to:\" is dropped, so the UI's says it once", () => {
    expect(effectLine("Wants to: click \"Send\" on mail.example.com", null)).toBe("click \"Send\" on mail.example.com");
    expect(effectLine("wants to:   open a new tab", null)).toBe("open a new tab");
  });

  test("raw JSON arguments at the end go, when the detail carries them", () => {
    const args = '{"action":"new","url":"https://en.wikipedia.org/wiki/Main_Page"}';
    expect(effectLine(`Wants to: Use the browser: tabs ${args}`, args)).toBe("Use the browser: tabs");
    expect(effectLine("Use the browser: tabs [1,2]", "[1,2]")).toBe("Use the browser: tabs");
  });

  test("without a detail, nothing is hidden: the arguments stay in the line", () => {
    const line = 'Use the browser: tabs {"action":"close"}';
    expect(effectLine(line, null)).toBe(line);
  });

  test("braces that aren't a whole JSON value stay (they are the action's own words)", () => {
    expect(effectLine("type {name} into the form", '{"text":"x"}')).toBe("type {name} into the form");
    expect(effectLine('search for "{a: 1}"', '{"q":"a"}')).toBe('search for "{a: 1}"');
  });

  test("a line that is only arguments keeps them rather than going blank", () => {
    expect(effectLine('{"action":"new"}', '{"action":"new"}')).toBe('{"action":"new"}');
  });
});
