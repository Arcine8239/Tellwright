// A block's short date leaves out only what everyone knows: this year.
import { afterAll, beforeAll, expect, it } from "vitest";
import i18n from "i18next";
import { fmtDate, fmtShortDate } from "./parts";

const before = i18n.language;
beforeAll(() => void (i18n.language = "de"));
afterAll(() => void (i18n.language = before));

it("a day this year has no year; any other day keeps it", () => {
  expect(fmtShortDate("2026-12-09", 2026)).toBe("9. Dez.");
  expect(fmtShortDate("2027-12-09", 2026)).toBe("9. Dez. 2027");
  expect(fmtDate("2026-12-09")).toBe("9. Dez. 2026");
});
it("what is not a date is shown as it came", () => expect(fmtShortDate("2026-soon", 2026)).toBe("2026-soon"));
