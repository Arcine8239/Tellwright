// The table finder and the formula guard exist twice: here (what the screen shows and Copy takes) and in the
// core's agent/table.rs (what Save writes). Both read the same two fixtures (app/core/tests/fixtures), so a
// table number or a guarded cell cannot differ between them without one of the two test suites saying so.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, test } from "vitest";
import { guardCell, parseAnswer } from "./pipeTable";

const fixture = <T>(name: string): T[] => JSON.parse(readFileSync(resolve(__dirname, "../../../../core/tests/fixtures", name), "utf8")) as T[];

const tableCases = fixture<{ name: string; answer: string; tables: string[][][] }>("chat-tables.json");
const guardCases = fixture<{ cell: string; guarded: boolean }>("chat-guard-cells.json");

describe("the tables of an answer are the core's (chat-tables.json)", () => {
  test("the fixture has its cases", () => expect(tableCases.length).toBeGreaterThanOrEqual(22));
  test.each(tableCases)("$name", ({ answer, tables }) => {
    const got = parseAnswer(answer).flatMap((s) => (s.kind === "table" ? [[s.table.headers, ...s.table.rows]] : []));
    expect(got).toEqual(tables);
  });
});

describe("the guarded cells are the core's (chat-guard-cells.json)", () => {
  test("the fixture has its cases", () => expect(guardCases.length).toBeGreaterThanOrEqual(33));
  test.each(guardCases)("$cell guarded: $guarded", ({ cell, guarded }) => expect(guardCell(cell).guarded).toBe(guarded));
});
