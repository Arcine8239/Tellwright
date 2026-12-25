// d319 and d321: sentences that said more than the app does. The chat's words go to
// Anthropic, words spoken to the agent leave as text, and a saved file may sit in a folder that syncs.
// Audio: the agent can upload a file you approve on a card, so the claim is about Whisper on its own.
// The wording is the ruling's; change it only with a new one, checked against what the code sends.
import { describe, expect, it } from "vitest";
import en from "./locales/en/translation.json";
import notes from "../content/release-notes/0.3.0.md?raw";

describe("privacy sentences (d319, d321)", () => {
  it("no ask on the Dashboard is claimed only for adding, or for the agent's own blocks left alone (d326)", () => {
    expect(en.agent.jobs.auto.dashboard).toBe(
      "No ask needed: it adds to your Dashboard, or changes a block the agent made and you haven’t pinned or edited. A removed or rewritten block can’t be brought back.",
    );
  });

  it("the empty Chat screen says what is sent to Anthropic", () => {
    expect(en.agent.chat.list.emptyBody).toBe(
      "Ask for something. Your chats are saved on this PC. What you ask, what the agent reads to do the job, earlier messages in the chat and your saved shortcuts are sent to Anthropic to get the answer. Each message is a normal job with the same limits and the same asks.",
    );
  });

  it("the save card claims only what Tellwright itself does, and says when the folder syncs", () => {
    expect(en.agent.chat.save.stays).toBe("Tellwright saves this where you choose and doesn't send it anywhere.");
    expect(en.agent.chat.save.synced).toBe("This folder syncs to the cloud, so the file will be uploaded.");
  });

  // The core's synced check matches Dropbox, Google Drive and iCloud too, so no one service is named.
  it("the synced notes folder warning names no one service", () => {
    expect(en.dictationSettings.notes.synced).toBe(
      "This folder syncs to the cloud, so your notes and meeting transcripts will be uploaded. Pick a folder that doesn't sync to keep them on this PC.",
    );
  });

  // The key is read and handed to the agent, which sends it to Anthropic with each request. AI models
  // has a key box, so no line may say the app never asks for one.
  it("the agent step says what the key is read for", () => {
    expect(en.firstrun.agent.never).toBe(
      "Tellwright reads the key only to run the agent and never shows it. You can also save a key later under AI models.",
    );
  });

  it("neither agent setup line denies the key box in AI models", () => {
    expect(en.firstrun.agent.checkedAtStart).toContain("save a key later under AI models");
    expect(JSON.stringify(en.firstrun.agent)).not.toContain("never asks");
  });

  // The agent's models are Anthropic's, so "every model" was false.
  it("the last first-run page speaks of the speech and writing models only", () => {
    expect(en.firstrun.done.modelsAllBody).toBe("The speech and writing models are all on this PC");
  });

  it("a speech model's line speaks of audio Tellwright sends on its own, not of everything you say", () => {
    expect(en.dictationSettings.models.speechLocal).toBe("Runs on this PC. Tellwright never uploads your audio on its own.");
  });

  it("the microphone screen says the same of audio", () => {
    expect(en.onboarding.permissions.microphone.why).toBe(
      "So Tellwright can hear you. Audio is turned into text on this computer, and Tellwright never uploads it on its own.",
    );
  });
});

describe("when the agent asks, said as it is (d332)", () => {
  it("the step lines claim no undo that isn't there", () => {
    expect(en.agent.jobs.auto.whisper).toBe("No ask needed: it changes nothing you already have in Tellwright.");
    expect(en.agent.jobs.auto.opening_page).toBe("No ask needed: opening a page normally only reads it.");
  });

  it("no text says the agent asks before anything it can't easily undo", () => {
    const all = JSON.stringify(en);
    expect(all).not.toMatch(/easily (be )?undo|change inside Tellwright you can undo|opening a page doesn/i);
  });

  it("the long ask lines say what it can remove for good without asking", () => {
    expect(en.agent.jobs.emptyAsks).toBe(
      "It asks you first before things like sending to people, spending money or changing your accounts or settings. It goes by the button’s name and the page, so watch it on anything that matters. It can remove or rewrite a Dashboard block it made, that you haven’t edited or pinned, without asking, and that can’t be undone.",
    );
    // The agent step carries it lower down, under a short intro (the step's test shows it on screen).
    expect(en.firstrun.agent.dashboard).toBe(
      "It can remove or rewrite a Dashboard block it made, that you haven't edited or pinned, without asking, and that can't be undone.",
    );
    expect(en.firstrun.welcome.agentBody).toContain("asking first before things like sending or paying.");
  });
});

describe("recording a call: Always is said wherever asking first is (d333)", () => {
  it("the call card says what its Always button does", () => {
    expect(en.overlay.callPrompt.always).toBe("Always for {{app}}");
    expect(en.overlay.callPrompt.body).toBe("{{app}}'s audio and your mic, saved on this PC. Nothing is recorded until you choose. After Always for {{app}}, later calls record without asking; to stop that, set {{app}} to Ask under Meetings, Settings, Calls.");
  });

  it("every card line about recording without asking says where to stop it", () => {
    expect(en.overlay.callPrompt.alwaysOn).toBe("{{app}} is set to Always. To change it, go to Meetings, Settings, Calls.");
  });

  it("What's New names the button and the way back", () => {
    expect(notes).toContain("- When a call starts in the Zoom app, Tellwright asks if you want to record it, and records nothing until you answer, unless you chose Always for Zoom. To undo that, go to Meetings, then Settings, and under Calls set Zoom to Ask. To turn call detection off, switch off \"Detect calls\" there. It hasn't been tried on a real call yet.");
    // The switch it points to.
    expect([en.meetings.settings, en.meetings.calls.group, en.meetings.calls.ask]).toEqual(["Settings", "Calls", "Ask"]);
  });

  it("What's New says the extension is for calls in the browser", () => {
    expect(notes).toContain("- The browser extension for Google Meet and Zoom calls in the browser is included, but it hasn't been tried in a real meeting yet.");
  });
});
