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
    const { lead, body } = summaryParts("## Overview\nFirst.\n\n- and a point\n## More\n- x");
    expect(lead).toBe("First.");
    expect(body).toBe("## Overview\n\n- and a point\n## More\n- x");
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
      expect(summaryParts(own)).toEqual({ lead: null, more: "", tasks: [], body: own });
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
    expect(summaryParts(fenced)).toEqual({ lead: null, more: "", tasks: [], body: fenced });
  });
});
