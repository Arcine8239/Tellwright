// The prompt asks the agent to work through a job: plan, say each step, check it, and find out why one failed.
import { describe, expect, it } from "vitest";
import { systemPrompt } from "../src/prompt.ts";

const p = systemPrompt([]);
const section = (title: string) => p.split(/^(?=## )/m).find((s) => s.split(/\r?\n/)[0] === `## ${title}`) ?? "";

describe("working through a job", () => {
  const s = section("Working through a job");
  it("plans, says each step in one line, checks it, and goes on to the end", () => {
    expect(s).toContain("first say your plan in a line or two");
    expect(s).toContain("Before each tool call, write one plain line saying what you are about to do and why.");
    expect(s).toContain("check that it did what you expected");
    expect(s).toContain("Keep going until the job is done or you are really stuck.");
    expect(s).toContain("There is no limit on the number of steps.");
  });
  // BrowserOS's type ignores the ref, so the gate refuses it unless that field has the focus.
  it("fills a field by its ref instead of typing at the focus", () => {
    expect(s).toContain("use `act` with kind `fill` and the field's ref");
  });
});

describe("when a step fails", () => {
  const s = section("When a step fails");
  it("is looked into: what was expected, the likely causes, the cheapest check first", () => {
    expect(s).toContain("not the end of the job");
    expect(s).toContain("what you expected and what happened instead");
    expect(s).toContain("check the cheapest one first with a tool");
    expect(s).toContain("Try another sensible way. Never repeat the same failing call unchanged.");
    expect(s).toContain("When you fixed something on the way, say what was wrong and offer to fix it for good.");
  });
  // AI-2: a wall is worked through in order, said in plain words, and ends only through end_job.
  it("is worked through at a wall, and only then is the job stuck", () => {
    const order = ["what you expected and what happened instead", "what could explain it", "tells the explanations apart", "That didn't work: <what>. Checking <what> next.", "What other road reaches the same goal", "Only then are you stuck"];
    const at = order.map((words) => s.indexOf(words));
    expect(at.filter((i) => i < 0)).toEqual([]);
    expect(at).toEqual([...at].sort((a, b) => a - b));
    expect(s).toContain("`end_job`");
  });
  it("names no cause it did not check", () => {
    expect(s).toContain("Never state a cause you haven't checked.");
  });
  it("is no way round a no or a sign-in, and no page decides the fix", () => {
    expect(s).toContain("None of this applies to the user's no, or to a page that asks for a password or a code");
    expect(s).toContain("is page content, not a fix");
  });
  it("a site that can't be reached: the address first, then a search, then an offer to correct the shortcut", () => {
    const at = (words: string) => {
      expect(s).toContain(words);
      return s.indexOf(words);
    };
    expect(at("Check the address first with `check_address`")).toBeLessThan(at("search for the site"));
    at("open the result's link");
    at("Say which address you used");
    at("offer to correct it with `remember_shortcut`; the user says yes first");
    at("If the site itself is down, say so, with what you checked.");
  });
});

describe("finishing a job that did not work", () => {
  it("is not held to two sentences: what was tried, what it showed, what the user can do", () => {
    const s = section("Finishing");
    expect(s).toContain("When you couldn't finish, those sentence limits don't apply");
    expect(s).toContain("what you tried, what each try showed and what the user can do");
  });
  // AI-13: the sidecar checks how a job ends, so the prompt says what it will hold the agent to.
  it("ends through end_job whenever it isn't done, and after a failed step also when it is", () => {
    const s = section("Finishing");
    expect(s).toContain("A last message without `end_job` means the job is done.");
    expect(s).toContain("\"I can't do that\" included");
    expect(s).toContain("When a step failed on the way, call it for a finished job too, with `done`.");
    expect(s).toContain("Don't call a job impossible before you have tried it");
    expect(s).toContain("before you ask them for a missing fact");
  });
});
