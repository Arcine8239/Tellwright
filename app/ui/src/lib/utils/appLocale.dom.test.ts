// @vitest-environment happy-dom
// vc-hunt-L32: dates and numbers follow the app's language, not Windows'. Some places passed no
// locale (the system's), others the app's, so one page could show both.
import i18n from "i18next";
import { afterAll, beforeAll, describe, expect, test } from "vitest";
import { formatBytes } from "@/app/legacyHistory";
import { fmtNum, sortRows } from "@/blocks/logic";
import { fmtDate, fmtRelative } from "@/blocks/parts";
import { formatModelSize } from "./format";

describe("vc-hunt-L32: one locale rule, the app's language", () => {
  let before: string | undefined;
  beforeAll(async () => {
    if (!i18n.isInitialized) await i18n.init({ lng: "en", resources: {} });
    before = i18n.language;
    // German, so the app's choice shows against an English system.
    i18n.language = "de";
  });
  afterAll(() => {
    i18n.language = before!;
  });

  test("numbers and sizes", () => {
    expect(fmtNum(1234.5)).toBe("1.234,5");
    expect(formatModelSize(1536)).toBe("1,5 GB");
    expect(formatModelSize(12.5)).toBe("12,5 MB");
    expect(formatBytes(1536)).toBe("1,5 KB");
  });

  test("dates and relative times", () => {
    expect(fmtDate("2026-12-09")).toBe("9. Dez. 2026");
    expect(fmtRelative("2026-12-09T11:00:00Z", Date.parse("2026-12-09T12:00:00Z"))).toBe(
      new Intl.RelativeTimeFormat("de", { numeric: "auto", style: "short" }).format(-1, "hour"),
    );
  });

  test("sort order", () => {
    // Swedish puts ä after z; English and German don't.
    i18n.language = "sv";
    const rows = sortRows([{ a: "ä" }, { a: "z" }], { key: "a", dir: "asc" });
    expect(rows.map((r) => r.a)).toEqual(["z", "ä"]);
  });
});
