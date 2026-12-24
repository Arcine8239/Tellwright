// The practice box on All set (t9 onboarding-tryit): one take of the real D1-FLOW dictation, scored
// only on the core's overlay events, taught as planner #39's lesson (the keybind is a toggle):
// 1 press the keybind (Show); 2 speak, the words show on the overlay (Live); 3 optionally "hey
// whisper", what it's for, Enter (ContextStart / Context / ContextConfirmed, the pulse); 4 speak on,
// then Enter for the draft (Loading / DraftChunk / DraftReplace, then DraftDone); 5 Enter or click to
// accept (Inserted); 6 the keybind again at any time cancels, nothing inserted (Hide). Error: why.
import { describe, expect, it } from "vitest";
import {
  PRACTICE_START,
  practiceStep,
  takeSteps,
  type PracticeState,
} from "./practice";

const run = (...events: Array<Record<string, unknown>>): PracticeState =>
  events.reduce<PracticeState>(
    (s, e) => practiceStep(s, e as { type: string }),
    PRACTICE_START,
  );
const SHOW = { type: "Show", placement: "none", rect: null };
const LIVE = { type: "Live", done: "can we move", partial: "the review" };

describe("practiceStep", () => {
  it("starts ready: nothing heard, no context, no error", () => {
    expect(PRACTICE_START).toEqual({
      phase: "ready",
      error: null,
      heard: false,
      context: "none",
    });
  });

  it("Show starts a take: listening, nothing heard yet", () => {
    expect(run(SHOW)).toMatchObject({ phase: "listening", heard: false });
  });

  it("live words mark it heard, still listening", () => {
    expect(run(SHOW, LIVE)).toMatchObject({ phase: "listening", heard: true });
    expect(run(SHOW, { type: "Live", done: "", partial: "" }).heard).toBe(
      false,
    );
  });

  it('"hey whisper" opens the context, Enter adds it (the pulse), and dictation goes on', () => {
    const open = run(SHOW, LIVE, { type: "ContextStart" });
    expect(open).toMatchObject({ phase: "listening", context: "open" });
    expect(
      practiceStep(open, { type: "Context", text: "an email" }).context,
    ).toBe("open");
    const added = run(
      SHOW,
      LIVE,
      { type: "ContextStart" },
      { type: "ContextConfirmed" },
    );
    expect(added).toMatchObject({ phase: "listening", context: "added" });
  });

  it("a cancelled context is as if never asked", () => {
    expect(
      run(SHOW, { type: "ContextStart" }, { type: "ContextCancelled" }).context,
    ).toBe("none");
  });

  it("the draft being written (Loading, DraftChunk, DraftReplace) is writing", () => {
    expect(run(SHOW, { type: "Loading" }).phase).toBe("writing");
    expect(run(SHOW, { type: "DraftChunk", text: "Hi" }).phase).toBe("writing");
    expect(
      run(
        SHOW,
        { type: "DraftChunk", text: "Hi" },
        { type: "DraftReplace", text: "Hi." },
      ).phase,
    ).toBe("writing");
  });

  it("DraftDone is draft: ready to accept", () => {
    expect(
      run(
        SHOW,
        { type: "DraftChunk", text: "Hi" },
        { type: "DraftDone", missing: [] },
      ).phase,
    ).toBe("draft");
  });

  it("Inserted typed or pasted is done; clipboard is copied; partly typed is its own result", () => {
    const take = [SHOW, { type: "DraftDone", missing: [] }];
    expect(run(...take, { type: "Inserted", via: "typed" }).phase).toBe("done");
    expect(run(...take, { type: "Inserted", via: "pasted" }).phase).toBe(
      "done",
    );
    expect(run(...take, { type: "Inserted", via: "clipboard" }).phase).toBe(
      "copied",
    );
    // t9-vf-104: part of it did go in, so it isn't "couldn't type here".
    expect(run(...take, { type: "Inserted", via: "partly_typed" }).phase).toBe(
      "partly",
    );
  });

  it("the Hide after an insert keeps the result, and what the take did", () => {
    const take = [
      SHOW,
      LIVE,
      { type: "ContextStart" },
      { type: "ContextConfirmed" },
      { type: "DraftDone", missing: [] },
    ];
    expect(
      run(...take, { type: "Inserted", via: "typed" }, { type: "Hide" }),
    ).toMatchObject({
      phase: "done",
      heard: true,
      context: "added",
    });
    expect(
      run(...take, { type: "Inserted", via: "clipboard" }, { type: "Hide" })
        .phase,
    ).toBe("copied");
  });

  it("the keybind again (a Hide with nothing inserted) cancels, from any point of the take", () => {
    expect(run(SHOW, { type: "Hide" }).phase).toBe("cancelled");
    expect(
      run(SHOW, LIVE, { type: "ContextStart" }, { type: "Hide" }).phase,
    ).toBe("cancelled");
    expect(
      run(SHOW, { type: "DraftChunk", text: "Hi" }, { type: "Hide" }).phase,
    ).toBe("cancelled");
    expect(
      run(SHOW, { type: "DraftDone", missing: [] }, { type: "Hide" }).phase,
    ).toBe("cancelled");
  });

  it("a stray Hide before any take changes nothing", () => {
    expect(run({ type: "Hide" })).toEqual(PRACTICE_START);
  });

  it("Error is failed with the core's message, and the Hide after it keeps it", () => {
    const failed = run(SHOW, { type: "Error", message: "mic_permission" });
    expect(failed).toMatchObject({ phase: "failed", error: "mic_permission" });
    expect(practiceStep(failed, { type: "Hide" })).toEqual(failed);
  });

  it("a new Show after any result starts a fresh take", () => {
    const failed = run(
      SHOW,
      LIVE,
      { type: "ContextStart" },
      { type: "Error", message: "model_failed" },
    );
    expect(practiceStep(failed, SHOW)).toEqual({
      phase: "listening",
      error: null,
      heard: false,
      context: "none",
    });
    const done = run(
      SHOW,
      { type: "DraftDone" },
      { type: "Inserted", via: "typed" },
    );
    expect(practiceStep(done, SHOW).phase).toBe("listening");
  });

  it("events that aren't part of a dictation take leave it alone", () => {
    const listening = run(SHOW);
    for (const type of [
      "Mode",
      "Commenting",
      "WorkPrompt",
      "AgentStart",
      "AgentSent",
    ]) {
      expect(practiceStep(listening, { type })).toEqual(listening);
      expect(practiceStep(PRACTICE_START, { type })).toEqual(PRACTICE_START);
    }
    // A finished take ignores a late event of the take it ended.
    const done = run(SHOW, { type: "DraftDone" }, { type: "Inserted", via: "typed" });
    for (const e of [
      LIVE,
      { type: "ContextStart" },
      { type: "DraftChunk", text: "x" },
      { type: "DraftDone" },
      { type: "Inserted", via: "clipboard" },
    ]) {
      expect(practiceStep(done, e)).toEqual(done);
    }
  });

  // t9-vf-106: a take whose Show came before the box was listening is joined where it is.
  it("a mid-take event before any Show joins the take", () => {
    expect(run(LIVE)).toMatchObject({ phase: "listening", heard: true });
    expect(run({ type: "ContextStart" })).toMatchObject({
      phase: "listening",
      context: "open",
    });
    expect(run({ type: "DraftChunk", text: "Hi" }).phase).toBe("writing");
    expect(run({ type: "DraftDone", missing: [] }).phase).toBe("draft");
    expect(run({ type: "Inserted", via: "typed" }).phase).toBe("done");
    // but not the context's Enter or a cancel, which say nothing about where a take is.
    expect(run({ type: "ContextConfirmed" })).toEqual(PRACTICE_START);
    expect(run({ type: "Hide" })).toEqual(PRACTICE_START);
  });

  // t9-vf-105: a comment on the draft rewrites it, with no new Show.
  it("a rewrite after a comment is writing again, then a new draft", () => {
    const draft = run(SHOW, LIVE, { type: "DraftDone", missing: [] });
    const rewriting = run(
      SHOW,
      LIVE,
      { type: "DraftDone", missing: [] },
      { type: "Commenting", on: true },
      { type: "Commenting", on: false },
      { type: "DraftChunk", text: "Hello" },
    );
    expect(draft.phase).toBe("draft");
    expect(rewriting.phase).toBe("writing");
    expect(practiceStep(draft, { type: "Loading" }).phase).toBe("writing");
    expect(
      practiceStep(rewriting, { type: "DraftDone", missing: [] }).phase,
    ).toBe("draft");
  });
  it("an Error without a usable message still fails, with no reason", () => {
    expect(run(SHOW, { type: "Error" })).toMatchObject({
      phase: "failed",
      error: null,
    });
    expect(run(SHOW, { type: "Error", message: "  " })).toMatchObject({
      phase: "failed",
      error: null,
    });
  });
});

// t9-vf-102: the core keeps a failed take open (its error card has Try again, Use my words and
// accept plain); each way it finishes scores like any take. fail() shows the overlay first, so an
// Error comes after a Show.
describe("a take that recovers after an Error", () => {
  const failedAfterWords = () =>
    run(
      SHOW,
      LIVE,
      { type: "Loading" },
      { type: "Show", placement: "centered", rect: null },
      { type: "Error", message: "model_failed" },
    );

  it("Try again rewrites (no new Show): writing, the draft, then Enter puts it in", () => {
    const failed = failedAfterWords();
    expect(failed.phase).toBe("failed");
    const retry = [
      { type: "Loading" },
      { type: "DraftChunk", text: "Can we move" },
      { type: "DraftReplace", text: "Can we move the review?" },
    ];
    const writing = retry.reduce(practiceStep, failed);
    expect(writing).toMatchObject({ phase: "writing", error: null });
    const draft = practiceStep(writing, { type: "DraftDone", missing: [] });
    expect(draft.phase).toBe("draft");
    expect(practiceStep(draft, { type: "Inserted", via: "typed" }).phase).toBe(
      "done",
    );
  });

  it("Try again straight to a draft (no chunks) still scores", () => {
    const draft = practiceStep(failedAfterWords(), {
      type: "DraftDone",
      missing: [],
    });
    expect(draft).toMatchObject({ phase: "draft", error: null });
  });

  it("Try again before any words listens again: a fresh take", () => {
    const failed = run(
      SHOW,
      { type: "Show", placement: "centered", rect: null },
      { type: "Error", message: "mic_permission" },
    );
    expect(practiceStep(failed, SHOW)).toEqual({
      ...PRACTICE_START,
      phase: "listening",
    });
  });

  it("the error card's Show keeps what the take did, so the recovery shows it", () => {
    const failed = run(
      SHOW,
      LIVE,
      { type: "ContextStart" },
      { type: "ContextConfirmed" },
      { type: "Loading" },
      { type: "Show", placement: "centered", rect: null },
      { type: "Error", message: "model_failed" },
    );
    expect(failed).toMatchObject({
      phase: "failed",
      heard: true,
      context: "added",
    });
    expect(
      takeSteps(practiceStep(failed, { type: "Inserted", via: "typed" })),
    ).toEqual(["done", "done", "done", "done", "done"]);
  });

  it("Use my words puts the plain words in: done", () => {
    expect(
      practiceStep(failedAfterWords(), { type: "Inserted", via: "pasted" }),
    ).toMatchObject({ phase: "done", error: null, heard: true });
  });

  it("accept plain puts them in too, and the result keeps its kind", () => {
    const failed = failedAfterWords();
    expect(practiceStep(failed, { type: "Inserted", via: "typed" }).phase).toBe(
      "done",
    );
    expect(
      practiceStep(failed, { type: "Inserted", via: "clipboard" }).phase,
    ).toBe("copied");
    expect(
      practiceStep(failed, { type: "Inserted", via: "partly_typed" }).phase,
    ).toBe("partly");
  });

  it("the Hide that closes it after the insert keeps the result", () => {
    const done = practiceStep(failedAfterWords(), {
      type: "Inserted",
      via: "typed",
    });
    expect(practiceStep(done, { type: "Hide" }).phase).toBe("done");
  });

  it("cancelling the error card (a Hide, nothing inserted) keeps the error", () => {
    const failed = failedAfterWords();
    expect(practiceStep(failed, { type: "Hide" })).toEqual(failed);
  });

  it("the steps follow the recovery: writing, then accept, then all done", () => {
    const failed = failedAfterWords();
    const writing = practiceStep(failed, { type: "DraftChunk", text: "Hi" });
    expect(takeSteps(writing)).toEqual(["done", "done", "optional", "done", "todo"]);
    const draft = practiceStep(writing, { type: "DraftDone", missing: [] });
    expect(takeSteps(draft)).toEqual(["done", "done", "optional", "done", "now"]);
    expect(
      takeSteps(practiceStep(failed, { type: "Inserted", via: "pasted" })),
    ).toEqual(["done", "done", "optional", "done", "done"]);
  });
});

// The five lesson lines, in order: press, speak, (optional) context, Enter for the draft, accept.
describe("takeSteps", () => {
  it("before a take, after a cancel and after an error: press the keybind", () => {
    const fresh = ["now", "todo", "optional", "todo", "todo"];
    expect(takeSteps(PRACTICE_START)).toEqual(fresh);
    expect(takeSteps(run(SHOW, LIVE, { type: "Hide" }))).toEqual(fresh);
    expect(takeSteps(run(SHOW, { type: "Error", message: "x" }))).toEqual(
      fresh,
    );
  });
  it("listening, nothing heard yet: speak", () => {
    expect(takeSteps(run(SHOW))).toEqual([
      "done",
      "now",
      "optional",
      "todo",
      "todo",
    ]);
  });
  it("words heard: speak on, then Enter for the draft (context still optional)", () => {
    expect(takeSteps(run(SHOW, LIVE))).toEqual([
      "done",
      "done",
      "optional",
      "now",
      "todo",
    ]);
  });
  it('"hey whisper": the context line is the one to do', () => {
    expect(takeSteps(run(SHOW, LIVE, { type: "ContextStart" }))).toEqual([
      "done",
      "done",
      "now",
      "todo",
      "todo",
    ]);
  });
  it("context added: back to Enter for the draft", () => {
    expect(
      takeSteps(
        run(SHOW, LIVE, { type: "ContextStart" }, { type: "ContextConfirmed" }),
      ),
    ).toEqual(["done", "done", "done", "now", "todo"]);
  });
  it("writing, then the draft to accept, then done", () => {
    expect(
      takeSteps(run(SHOW, LIVE, { type: "DraftChunk", text: "Hi" })),
    ).toEqual(["done", "done", "optional", "done", "todo"]);
    expect(takeSteps(run(SHOW, LIVE, { type: "DraftDone" }))).toEqual([
      "done",
      "done",
      "optional",
      "done",
      "now",
    ]);
    expect(
      takeSteps(
        run(
          SHOW,
          LIVE,
          { type: "DraftDone" },
          { type: "Inserted", via: "typed" },
        ),
      ),
    ).toEqual(["done", "done", "optional", "done", "done"]);
    expect(
      takeSteps(
        run(SHOW, LIVE, { type: "DraftDone" }, { type: "Inserted", via: "partly_typed" }),
      ),
    ).toEqual(["done", "done", "optional", "done", "done"]);
  });
  it("Enter with no words heard still moves on to the draft", () => {
    expect(takeSteps(run(SHOW, { type: "DraftDone" }))).toEqual([
      "done",
      "done",
      "optional",
      "done",
      "now",
    ]);
  });
});
