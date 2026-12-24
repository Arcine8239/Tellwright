// Planner's ruling on vb-chat4-copyformula-L3 (and fe1's Medium on Copy): Copy neutralises a cell a spreadsheet
// would run, exactly as Save does, by one function; a table never loses a cell past its header; a column sorts as
// numbers only when every cell has the same number-and-unit shape.
import { describe, expect, test } from "vitest";
import { cellCopyText, columnIsNumeric, guardCell, parseAnswer, toTsv, toTsvGuarded, type Segment } from "./pipeTable";

const tables = (s: Segment[]) => s.flatMap((x) => (x.kind === "table" ? [x.table] : []));

describe("guardCell: the one rule Copy and Save share", () => {
  test.each(["=1+1", '=HYPERLINK("http://x","y")', "+cmd|' /C calc'!A0", "@SUM(A1:A9)", "-2+3", "-5 kg", "\t=1+1", "\r=1+1"])(
    "%j starts a formula, so it gets a leading '",
    (cell) => expect(guardCell(cell)).toEqual({ text: `'${cell}`, guarded: true }),
  );

  test.each(["-5", "+3", "12.5", "-0.5", "0", "", "hello", "a=b", "'=1+1", " =1+1", "5 kg", "$5"])("%j is left as it is", (cell) =>
    expect(guardCell(cell)).toEqual({ text: cell, guarded: false }),
  );
});

describe("toTsvGuarded and cellCopyText", () => {
  test("a table copy guards the same cells Save would, headers too, and counts them", () => {
    const r = toTsvGuarded(["=x", "b"], [['=HYPERLINK("http://x")', "-5"], ["c", "+3"], ["@a", "d"]]);
    expect(r.text).toBe("'=x\tb\n\"'=HYPERLINK(\"\"http://x\"\")\"\t-5\nc\t+3\n'@a\td");
    expect(r.guarded).toBe(3);
  });

  test("nothing guarded counts zero and the text is toTsv's", () => {
    const r = toTsvGuarded(["a", "b"], [["1", "-2"], ["x y", "z"]]);
    expect(r.guarded).toBe(0);
    expect(r.text).toBe(toTsv(["a", "b"], [["1", "-2"], ["x y", "z"]]));
  });

  test("a tab or line break inside a cell is still a space, and a leading one is judged before it goes", () => {
    expect(toTsvGuarded(["a"], [["x\ty"], ["\t=1+1"]])).toEqual({ text: "a\nx y\n' =1+1", guarded: 1 });
  });

  test("a single cell copied on its own is guarded by the same rule", () => {
    expect(cellCopyText("=cmd()")).toBe("'=cmd()");
    expect(cellCopyText("-5")).toBe("-5");
    expect(cellCopyText("plain")).toBe("plain");
  });
});

describe("a table never loses a cell past its header", () => {
  test("a row with 5 cells under 3 headers widens the header with Column 4 and Column 5, and every row to 5", () => {
    const [t] = tables(parseAnswer("| a | b | c |\n| --- | --- | --- |\n| 1 |\n| 1 | 2 | 3 | 4 | 5 |"));
    expect(t.headers).toEqual(["a", "b", "c", "Column 4", "Column 5"]);
    expect(t.align).toHaveLength(5);
    expect(t.rows).toEqual([
      ["1", "", "", "", ""],
      ["1", "2", "3", "4", "5"],
    ]);
  });

  test("Copy keeps all five", () => {
    const [t] = tables(parseAnswer("| a | b | c |\n| --- | --- | --- |\n| 1 | 2 | 3 | 4 | 5 |"));
    expect(toTsv(t.headers, t.rows)).toBe("a\tb\tc\tColumn 4\tColumn 5\n1\t2\t3\t4\t5");
  });

  test("a table whose rows fit its header is unchanged", () => {
    const [t] = tables(parseAnswer("| a | b |\n| --- | --- |\n| 1 | 2 |"));
    expect(t.headers).toEqual(["a", "b"]);
    expect(t.rows).toEqual([["1", "2"]]);
  });
});

describe("a column sorts as numbers only when every cell has the same number-and-unit shape", () => {
  const col = (...cells: string[]) => columnIsNumeric(cells.map((c) => [c]), 0);
  test("the same unit is numbers", () => {
    expect(col("5 kg", "10 kg", "2 kg")).toBe(true);
    expect(col("$5", "$10")).toBe(true);
    expect(col("12%", "7%")).toBe(true);
    expect(col("5", "10", "-2")).toBe(true);
  });
  test("different units, a unit beside none, or different currencies are text", () => {
    expect(col("5 kg", "10 kg", "2 g")).toBe(false);
    expect(col("5", "10 kg")).toBe(false);
    expect(col("$5", "€3")).toBe(false);
    expect(col("12%", "7")).toBe(false);
  });
  test("empty cells do not count, and the unit's case does not matter", () => {
    expect(col("5 kg", "", "10 KG")).toBe(true);
  });
});

describe("guardCell matches the core's Save (agent/table.rs guard): a plain number stays a number", () => {
  test.each(["+1,234", "-1,234.50", "-.5", "+3e5", "-1.5E-3", "-0"])("%j is a number to both", (cell) =>
    expect(guardCell(cell)).toEqual({ text: cell, guarded: false }),
  );
  test.each(["-1,", "-5.", "+e5", "-", "-1e", "-5-3"])("%j is not a number to either, so it is guarded", (cell) =>
    expect(guardCell(cell)).toEqual({ text: `'${cell}`, guarded: true }),
  );
  test("a space before the = is left as it is: a spreadsheet pastes it as text, and the core does the same", () => {
    expect(guardCell("  =1+1")).toEqual({ text: "  =1+1", guarded: false });
  });
});

// d305 (vb-chat9-tsvquote-L1): a spreadsheet reads a double quote in pasted tab-separated text as a text
// qualifier: it takes the quotes off, which can uncover a formula, and an unclosed one swallows the cells after it.
describe("Copy and the double quote", () => {
  test("a table copy wraps a cell that holds a quote and doubles the quotes inside, headers too", () => {
    const r = toTsvGuarded(['"a"', "b"], [['"=HYPERLINK("http://x")"', 'say "hi"'], ['5" pipe', "plain"]]);
    expect(r.text).toBe('"""a"""\tb\n"""=HYPERLINK(""http://x"")"""\t"say ""hi"""\n"5"" pipe"\tplain');
  });

  test("an unclosed quote stays in its own cell", () => {
    expect(toTsv(["a", "b"], [['"abc', "next"]])).toBe('a\tb\n"""abc"\tnext');
  });

  test("the quoting comes after the guard, so the ' is inside the quotes", () => {
    const r = toTsvGuarded(["a"], [['=A1&"x"']]);
    expect(r).toEqual({ text: 'a\n"\'=A1&""x"""', guarded: 1 });
  });

  test("a tab inside a quoted cell is a space before the cell is wrapped", () => {
    expect(toTsv(["a"], [['x\t"y']])).toBe('a\n"x ""y"');
  });

  test.each(['"=1+1"', '"=HYPERLINK("http://x")', '""=1+1', '"@SUM(A1)', '"+cmd|x', '"-2+3'])(
    "a single cell %j is a quote before a formula start, so it gets a leading '",
    (cell) => expect(cellCopyText(cell)).toBe(`'${cell}`),
  );

  test.each(['"hello"', '"-5', '5" =x', 'say "=1"', '"'])("a single cell %j is copied as it is", (cell) =>
    expect(cellCopyText(cell)).toBe(cell),
  );
});

// d315: a paste can split on ";" too (Excel keeps the last Text to Columns delimiters for the session; not tried
// here), so a formula start after a ";" gets the guard, with the same rule as the core's Save.
describe("Copy and the semicolon", () => {
  test.each([
    ["a;=1+1", "a;'=1+1"],
    ['a;"=1+1"', `a;'"=1+1"`],
    ["a; =1+1", "a;' =1+1"],
    [";@SUM(A1)", ";'@SUM(A1)"],
    ["=x;+y", "'=x;'+y"],
    ["a;-5;=1", "a;-5;'=1"],
    ["a;-5", "a;-5"],
    ["a; -1,234;b", "a; -1,234;b"],
    ["a;b", "a;b"],
  ])("%j is copied as %j", (cell, want) => {
    expect(guardCell(cell).text).toBe(want);
    expect(cellCopyText(cell)).toBe(want);
  });

  test("a table copy guards every column and counts the cell once", () => {
    expect(toTsvGuarded(["a;=1", "b"], [["x", "p;=2;=3"]])).toEqual({ text: "a;'=1\tb\nx\tp;'=2;'=3", guarded: 2 });
  });

  test("a single cell that starts with a quote keeps the guard after its semicolon", () => {
    expect(cellCopyText('"a;=1+1')).toBe(`"a;'=1+1`);
    expect(cellCopyText('"=1;=2')).toBe(`'"=1;'=2`);
  });
});
