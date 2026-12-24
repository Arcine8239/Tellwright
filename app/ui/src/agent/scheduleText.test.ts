// t6-26: the Scheduled tab says a schedule's repeat in words and never shows a next run in the
// past.
import { beforeAll, describe, expect, it } from "vitest";
import i18n, { type TFunction } from "i18next";
import en from "@/i18n/locales/en/translation.json";
import { describeEvery, formatUsd, nextRunLabel } from "./scheduleText";

let t: TFunction;
beforeAll(async () => {
  await i18n.init({ lng: "en", resources: { en: { translation: en } }, interpolation: { escapeValue: false } });
  t = i18n.getFixedT("en");
});

describe("a schedule's repeat in words", () => {
  it.each([
    ["30m", "every 30 minutes"],
    ["5m", "every 5 minutes"],
    ["1h", "every hour"],
    ["2h", "every 2 hours"],
    ["1d", "every day"],
    ["3d", "every 3 days"],
    ["1w", "every week"],
    ["daily@07:00", "Every day at 7:00 AM"],
    ["weekdays@07:00", "Weekdays at 7:00 AM"],
    ["weekends@09:30", "Weekends at 9:30 AM"],
    ["mon,wed,fri@18:00", "Mon, Wed, Fri at 6:00 PM"],
  ])("%s is %j", (every, words) => {
    expect(describeEvery(every, t, "en-US")).toBe(words);
  });
  it("anything else is shown as stored", () => {
    expect(describeEvery("fortnightly", t, "en-US")).toBe("fortnightly");
  });
});

// t6-26 G7: the Agent page's running total of what the agent cost.
describe("money", () => {
  it.each([
    [0, "$0.00"],
    [0.004, "$0.004"],
    [0.0125, "$0.01"],
    [1.5, "$1.50"],
    [49.999, "$50.00"],
  ])("%s dollars is %s", (usd, text) => {
    expect(formatUsd(usd, "en-US")).toBe(text);
  });
});

describe("the next run", () => {
  const now = Date.parse("2026-12-01T10:00:00Z");
  const ago = (iso: string) => `rel(${iso})`;
  it("a future run is relative", () => {
    expect(nextRunLabel("2026-12-01T10:30:00Z", now, ago, t)).toBe("rel(2026-12-01T10:30:00Z)");
  });
  it("a run that is due (the core ticks each minute) says so, never a time ago", () => {
    expect(nextRunLabel("2026-12-01T09:59:48Z", now, ago, t)).toBe("due now");
    expect(nextRunLabel("2026-12-01T10:00:00Z", now, ago, t)).toBe("due now");
  });
});
