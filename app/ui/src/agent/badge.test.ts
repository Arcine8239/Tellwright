// Q5 (the morning report; the orchestrator's answer): the badge keeps counting finished jobs the user
// hasn't opened, and its tooltip says in plain words what it counts.
import i18n from "i18next";
import { beforeAll, describe, expect, test } from "vitest";
import en from "@/i18n/locales/en/translation.json";
import { badgeWords } from "./badge";

beforeAll(async () => {
  await i18n.init({ resources: { en: { translation: en } }, lng: "en", interpolation: { escapeValue: false } });
});
const say = (count: number, parts?: { asks: number; paused: number; unopened: number } | null) =>
  badgeWords(i18n.t.bind(i18n), count, parts);

describe("the agent badge's words", () => {
  test("name each part of the count", () => {
    expect(say(3, { asks: 1, paused: 0, unopened: 2 })).toBe(
      "3 waiting: 1 approval, 2 finished jobs you haven't opened",
    );
    expect(say(4, { asks: 2, paused: 2, unopened: 0 })).toBe("4 waiting: 2 approvals, 2 jobs paused at their spending limit");
    expect(say(1, { asks: 0, paused: 1, unopened: 0 })).toBe("1 waiting: 1 job paused at its spending limit");
    expect(say(1, { asks: 0, paused: 0, unopened: 1 })).toBe("1 waiting: 1 finished job you haven't opened");
    expect(say(6, { asks: 1, paused: 2, unopened: 3 })).toBe(
      "6 waiting: 1 approval, 2 jobs paused at their spending limit, 3 finished jobs you haven't opened",
    );
  });

  test("say the count alone when the parts are missing or don't add up", () => {
    expect(say(3)).toBe("3 things need you");
    expect(say(3, null)).toBe("3 things need you");
    expect(say(3, { asks: 1, paused: 0, unopened: 0 })).toBe("3 things need you");
    expect(say(1)).toBe("1 thing needs you");
  });

  test("say nothing with nothing waiting", () => {
    expect(say(0, { asks: 0, paused: 0, unopened: 0 })).toBe("");
  });
});
