import { describe, expect, it } from "vitest";
import { summaryParts } from "./summarySections";

const md = [
  "## Overview",
  "",
  "The launch moves to March 3rd. The payments bug is in the way.",
  "",
  "## Decisions",
  "- Launch on March 3rd",
  "## Payments",
  "- The retry fires twice.",
  "## Tasks",
  "- Mei: fix the retry (Thursday)",
  "- Jordan: mention the page (owner unsure) (context: said by Alex)",
  "- Sam: book a room (Friday) (owner unsure)",
].join("\n");

describe("the summary as the page sets it", () => {
  it("lifts the opening out, and its Overview heading when nothing else is under it", () => {
    const { lead, more, body } = summaryParts(md);
    expect(lead).toBe("The launch moves to March 3rd.");
    expect(more).toBe("The payments bug is in the way.");
    expect(body.startsWith("## Decisions")).toBe(true);
  });

  it("keeps the Overview heading over what else it holds", () => {
    const { lead, body, details } = summaryParts("## Overview\nFirst.\n\n- and a point\n## More\n- x");
    expect(lead).toBe("First.");
    expect(body).toBe("## Overview\n\n- and a point");
    expect(details).toBe("## More\n- x");
  });

  it("takes the tasks for the card, with the unsure mark apart", () => {
    const { tasks, body } = summaryParts(md);
    expect(tasks.map(({ markdown, unsure }) => [markdown, unsure])).toEqual([
      ["Mei: fix the retry (Thursday)", false],
      ["Jordan: mention the page (context: said by Alex)", true],
      ["Sam: book a room (Friday)", true],
    ]);
    expect(body).not.toContain("## Tasks");
    expect(body).toContain("- Launch on March 3rd");
  });

  it("leaves a Tasks section that says None, or holds prose, where it is", () => {
    for (const own of ["## A\n- x\n## Tasks\n- None", "## A\n- x\n## Tasks\nWe will see.\n- one"]) {
      expect(summaryParts(own)).toEqual({ lead: null, more: "", tasks: [], moments: "", details: "", body: own });
    }
  });

  it("keeps a task's indented second line with it, and stops at the next heading", () => {
    const { tasks, body } = summaryParts("## Tasks\n- Mei: fix\n  the retry\n## After\n- y");
    expect(tasks).toEqual([{ markdown: "Mei: fix the retry", unsure: false, line: "Mei: fix", marked: false }]);
    expect(body).toBe("## After\n- y");
  });

  it("reads the file's tick and takes the box off the words", () => {
    const { tasks } = summaryParts("## Tasks\n- [x] Mei: fix\n- [ ] Sam: book (owner unsure)");
    expect(tasks.map((t) => [t.markdown, t.line, t.marked])).toEqual([
      ["Mei: fix", "Mei: fix", true],
      ["Sam: book", "Sam: book (owner unsure)", false],
    ]);
  });

  it("does not end the lead sentence at an abbreviation or inside bold", () => {
    expect(summaryParts("Dr. Ito saw the fix, e.g. Monday's. It ships.").lead).toBe("Dr. Ito saw the fix, e.g. Monday's.");
    expect(summaryParts("We chose **Plan one. Then** nothing else. It ships.").lead).toBe("We chose **Plan one. Then** nothing else.");
    expect(summaryParts("No full stop here")).toMatchObject({ lead: "No full stop here", more: "" });
  });

  it("does not take a heading inside a code fence", () => {
    const fenced = "## Notes\n```\n## Tasks\n```\n- after";
    expect(summaryParts(fenced)).toEqual({ lead: null, more: "", tasks: [], moments: "", details: "", body: fenced });
  });
});

// The page's order: overview, the user's own headings, Decisions, Tasks,
// the flagged moments, then "All details" closed.
describe("the order of the summary's page", () => {
  const topics = [
    "## Overview",
    "The launch moves. It is blocked.",
    "## Payments",
    "- The retry fires twice.",
    "## Hiring",
    "- One role is frozen.",
    "## Other points",
    "- The room was cold.",
    "## Important moments",
    "- [04:10] The freeze was announced.",
    "## Decisions",
    "- Launch on March 3rd",
    "## Tasks",
    "- Mei: fix the retry (Thursday)",
  ].join("\n");

  it("folds the topics and other points of a meeting without notes", () => {
    const { body, tasks, moments, details } = summaryParts(topics);
    expect(body).toBe("## Decisions\n- Launch on March 3rd");
    expect(tasks).toHaveLength(1);
    expect(moments).toBe("## Important moments\n- [04:10] The freeze was announced.");
    expect(details).toBe("## Payments\n- The retry fires twice.\n## Hiring\n- One role is frozen.\n## Other points\n- The room was cold.");
  });

  it("keeps the user's own headings open, above the decisions, and folds only the rest", () => {
    const own = "# Budget\n- 30k\n### Travel\n- Halved.\n## Hiring\n- Nothing.\n## Other points\n- Cold.\n## Decisions\n- Cut travel";
    const { lead, body, moments, details } = summaryParts(own, "# Budget\nask Priya\n## Hiring");
    expect(lead).toBeNull();
    expect(body).toBe("# Budget\n- 30k\n### Travel\n- Halved.\n## Hiring\n- Nothing.\n## Decisions\n- Cut travel");
    expect(moments).toBe("");
    expect(details).toBe("## Other points\n- Cold.");
  });

  it("keeps a heading of the notes open under an Overview, whatever its case", () => {
    const { body, details } = summaryParts(topics, "## hiring\nsomething");
    expect(body).toBe("## Hiring\n- One role is frozen.\n## Decisions\n- Launch on March 3rd");
    expect(details).toContain("## Payments");
    expect(details).not.toContain("## Hiring");
  });

  it("keeps every heading but Other points open when notes were edited since", () => {
    const { body, details } = summaryParts("## Budget\n- 30k\n## Other points\n- Cold.", "## Money");
    expect(body).toBe("## Budget\n- 30k");
    expect(details).toBe("## Other points\n- Cold.");
  });

  it("puts every line of the summary in one place", () => {
    const { lead, more, body, tasks, moments, details } = summaryParts(topics);
    const shown = [lead, more, body, ...tasks.map((t) => `- ${t.line}`), moments, details].join("\n");
    for (const line of topics.split("\n")) {
      if (line === "## Overview" || line === "## Tasks") continue;
      for (const part of line === "The launch moves. It is blocked." ? ["The launch moves.", "It is blocked."] : [line]) {
        expect(shown.split(part)).toHaveLength(2);
      }
    }
  });
});
