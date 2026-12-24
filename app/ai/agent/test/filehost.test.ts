// vb-eg-filehost-L1: "README.md" or "deploy.sh" in a job names a file, not a site, though anyone can
// register those endings. Stub only: made-up jobs, nothing is opened.
import { describe, expect, it } from "vitest";
import { newCtx } from "../src/gate.ts";
import { browserVerdict, namedSite, RULE, type View } from "../src/policy.ts";

const view: View = { snapshot: 'RootWebArea "Inbox"', url: "https://mail.example.com/inbox" };
const go = (job: string, url: string) =>
  browserVerdict("mcp__browseros__navigate", { page: 1, action: "url", url }, view, newCtx(job, []));

describe("a file name in the job is not a site the user named", () => {
  it.each([
    ["summarise README.md for me", "readme.md"],
    ["fix the bug in setup.py", "setup.py"],
    ["why does deploy.sh fail?", "deploy.sh"],
    ["email me photos.zip", "photos.zip"],
    ["the clip is holiday.mov", "holiday.mov"],
    ["look at src/main.rs", "main.rs"],
    ["read C:\\work\\notes.md", "notes.md"],
    ["tidy https://github.com/acme/app/blob/main/CHANGELOG.md", "changelog.md"],
    ["compare docs/other.example.com with the draft", "other.example.com"],
  ])("%s: %s asks", (job, host) => {
    expect(go(job, `https://${host}/`)).toEqual({ kind: "ask", rule: RULE.link });
  });

  it("a shortcut's file name is not a site either", () => {
    expect(namedSite("deploy.sh", newCtx("release it", [{ name: "release", steps: "run deploy.sh" }]))).toBe(false);
  });

  it("nor does opening a file make its first part a hint", () => {
    expect([...newCtx("open playbook.md", []).hints]).not.toContain("playbook");
  });

  it.each([
    ["install it from https://bun.sh", "bun.sh"],
    ["read www.bun.sh for me", "bun.sh"],
    ["read bun.sh/docs/install", "bun.sh"],
    ["write to anna@firma.pl on their site", "firma.pl"],
    ["check bookings.example.com for marks", "bookings.example.com"],
    ["book a table on claude.ai", "claude.ai"],
    ["add it on notion.so", "notion.so"],
    ["tidy https://github.com/acme/app/blob/main/CHANGELOG.md", "github.com"],
  ])("%s: %s stays free", (job, host) => {
    expect(go(job, `https://${host}/`).kind).toBe("free");
  });
});
