// chat-4: the agent's answer may hold a Markdown pipe table. Whisper reads it with its own small parser
// (no remark-gfm: a package nobody needs for pipe tables). Alignment, escaped pipes, ragged rows, and
// "no table -> plain text" are the rules; the segments always add back up to the answer.
import { describe, expect, test } from "vitest";
import { columnIsNumeric, inlineText, numericValue, parseAnswer, toTsv, type Segment } from "./pipeTable";

const tables = (s: Segment[]) => s.flatMap((x) => (x.kind === "table" ? [x.table] : []));
const rejoin = (s: Segment[]) => s.map((x) => (x.kind === "text" ? x.text : x.table.raw)).join("\n");

describe("parseAnswer", () => {
  test("an answer with no table is one text segment, unchanged", () => {
    const md = "Here is what I found.\n\nTwo things | not a table\nbecause there is no rule row.";
    expect(parseAnswer(md)).toEqual([{ kind: "text", text: md }]);
  });

  test("a table with outer pipes: headers, rows, and the text around it kept", () => {
    const md = "Compared:\n\n| Laptop | Price |\n| --- | --- |\n| Aero 14 | $999 |\n| Zen 13 | $1,150 |\n\nBattery is next.";
    const segs = parseAnswer(md);
    expect(segs.map((s) => s.kind)).toEqual(["text", "table", "text"]);
    const [t] = tables(segs);
    expect(t.headers).toEqual(["Laptop", "Price"]);
    expect(t.rows).toEqual([
      ["Aero 14", "$999"],
      ["Zen 13", "$1,150"],
    ]);
    expect(segs[0]).toEqual({ kind: "text", text: "Compared:\n" });
    expect(segs[2]).toEqual({ kind: "text", text: "\nBattery is next." });
    expect(rejoin(segs)).toBe(md);
  });

  test("outer pipes are optional", () => {
    const [t] = tables(parseAnswer("a | b\n--|--\n1 | 2"));
    expect(t.headers).toEqual(["a", "b"]);
    expect(t.rows).toEqual([["1", "2"]]);
  });

  test("alignment comes from the rule row: left, centre, right, none", () => {
    const [t] = tables(parseAnswer("| a | b | c | d |\n| :-- | :-: | --: | --- |\n| 1 | 2 | 3 | 4 |"));
    expect(t.align).toEqual(["start", "center", "end", null]);
  });

  test("an escaped pipe stays inside its cell", () => {
    const [t] = tables(parseAnswer("| cmd | note |\n| --- | --- |\n| a \\| b | x |"));
    expect(t.rows).toEqual([["a | b", "x"]]);
  });

  test("ragged rows: a short row is padded with empty cells, extra cells widen the table (copyRuling.test.ts)", () => {
    const [t] = tables(parseAnswer("| a | b | c |\n| --- | --- | --- |\n| 1 |\n| 1 | 2 | 3 | 4 | 5 |"));
    expect(t.rows).toEqual([
      ["1", "", "", "", ""],
      ["1", "2", "3", "4", "5"],
    ]);
  });

  test("a header and a rule row of different widths is not a table", () => {
    const md = "| a | b | c |\n| --- | --- |\n| 1 | 2 | 3 |";
    expect(parseAnswer(md)).toEqual([{ kind: "text", text: md }]);
  });

  test("a rule row with other characters is not a table", () => {
    const md = "| a | b |\n| -x- | --- |\n| 1 | 2 |";
    expect(parseAnswer(md)).toEqual([{ kind: "text", text: md }]);
  });

  test("a table ends at the first blank line or line without a pipe", () => {
    const md = "| a |\n| --- |\n| 1 |\nnot a row\n| 2 |";
    const segs = parseAnswer(md);
    expect(tables(segs)[0].rows).toEqual([["1"]]);
    expect(segs[segs.length - 1]).toEqual({ kind: "text", text: "not a row\n| 2 |" });
  });

  test("a header with no rows is still a table with zero rows", () => {
    const [t] = tables(parseAnswer("| a | b |\n| --- | --- |"));
    expect(t.headers).toEqual(["a", "b"]);
    expect(t.rows).toEqual([]);
  });

  test("a table inside a code fence is code, not a table", () => {
    const md = "```\n| a | b |\n| --- | --- |\n| 1 | 2 |\n```";
    expect(parseAnswer(md)).toEqual([{ kind: "text", text: md }]);
  });

  test("two tables in one answer are two segments", () => {
    const md = "| a |\n| - |\n| 1 |\n\ntext\n\n| b |\n| - |\n| 2 |";
    const segs = parseAnswer(md);
    expect(tables(segs).map((t) => t.headers[0])).toEqual(["a", "b"]);
    expect(rejoin(segs)).toBe(md);
  });

  test("Windows line endings read the same", () => {
    const [t] = tables(parseAnswer("| a | b |\r\n| --- | --- |\r\n| 1 | 2 |\r\n"));
    expect(t.rows).toEqual([["1", "2"]]);
  });

  test("the segments always add back up to the answer", () => {
    const md = "x\n| a |\n| - |\n| 1 |\ny\n```\n| b |\n| - |\n```\nz";
    expect(rejoin(parseAnswer(md))).toBe(md);
  });
});

describe("inlineText", () => {
  test("bold, italic and code marks go; the words stay", () => {
    expect(inlineText("**Aero** _14_ `x`")).toBe("Aero 14 x");
  });
  test("a link keeps its address in words", () => {
    expect(inlineText("[Aero](https://example.com/a)")).toBe("Aero (https://example.com/a)");
  });
  test("a line break tag becomes a space", () => {
    expect(inlineText("a<br>b<br/>c")).toBe("a b c");
  });
  test("html is left as the text it is", () => {
    expect(inlineText("<img src=x onerror=alert(1)>")).toBe("<img src=x onerror=alert(1)>");
  });
});

describe("numericValue and columnIsNumeric", () => {
  test.each([
    ["$1,150", 1150],
    ["$999", 999],
    ["11 h", 11],
    ["12%", 12],
    ["1.2 kg", 1.2],
    ["-5", -5],
    ["+3.2", 3.2],
    ["−3", -3],
    ["1,234,567", 1234567],
  ])("%s is %d", (s, n) => expect(numericValue(s)).toBe(n));

  test.each(["", "abc", "1,2", "2026-12-10", "3.14.15", "12 apples and pears", "N/A", "$"])("%j is not a number", (s) =>
    expect(numericValue(s)).toBeNull(),
  );

  test("a column is numeric when every filled cell is, and at least one is", () => {
    expect(columnIsNumeric([["$1"], [""], ["$2"]], 0)).toBe(true);
    expect(columnIsNumeric([["$1"], ["n/a"]], 0)).toBe(false);
    expect(columnIsNumeric([[""], [""]], 0)).toBe(false);
  });
});

describe("toTsv", () => {
  test("the header row, then the rows, tab-separated", () => {
    expect(toTsv(["a", "b"], [["1", "2"], ["3", "4"]])).toBe("a\tb\n1\t2\n3\t4");
  });
  test("a tab or line break inside a cell becomes a space, so cells stay cells", () => {
    expect(toTsv(["a"], [["x\ty"], ["p\nq"]])).toBe("a\nx y\np q");
  });
});
