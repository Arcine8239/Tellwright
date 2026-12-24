// t6-26 (G6): the Activity tab says what the agent did in plain words, never the gate's raw
// "can_use_tool mcp__… toolu_…: allow" line, and keeps routine steps out of the way.
import i18n from "i18next";
import { beforeAll, describe, expect, test } from "vitest";
import en from "@/i18n/locales/en/translation.json";
import { describeLog, ruleWords, toolLabel } from "./logWords";

beforeAll(async () => {
  await i18n.init({ resources: { en: { translation: en } }, lng: "en", interpolation: { escapeValue: false } });
});
const say = (text: string) => describeLog(text, i18n.t.bind(i18n));

describe("a gate line", () => {
  test("a routine Tellwright step is worded and marked routine", () => {
    expect(say("can_use_tool mcp__whisper__add_block toolu_01AbC9xYz: allow")).toEqual({
      text: "Added a block",
      routine: true,
    });
    expect(say("can_use_tool mcp__whisper__create_tab toolu_02: allow")).toEqual({ text: "Opened a tab", routine: true });
    expect(say("can_use_tool mcp__whisper__read_note toolu_03: allow").routine).toBe(true);
  });

  test("Agent AI's new free tools (now, search_dashboard) are worded and routine", () => {
    expect(say("can_use_tool mcp__whisper__now toolu_20: allow")).toEqual({ text: "Checked the time", routine: true });
    expect(say("can_use_tool mcp__whisper__search_dashboard toolu_21: allow")).toEqual({
      text: "Searched the Dashboard",
      routine: true,
    });
    expect(say("can_use_tool mcp__whisper__search_dashboard toolu_22: deny").text).toBe(
      "Not allowed to search the Dashboard",
    );
    expect(toolLabel("mcp__whisper__now", i18n.t.bind(i18n))).toBe("Check the time");
  });

  test("a Tellwright step that needs the user's OK stays in view", () => {
    expect(say("can_use_tool mcp__whisper__write_note toolu_04: allow")).toEqual({ text: "Saved a note", routine: false });
    expect(say("can_use_tool mcp__whisper__schedule_job toolu_05: allow")).toEqual({
      text: "Scheduled a job",
      routine: false,
    });
  });

  test("a denial is never routine and says what was stopped", () => {
    expect(say("can_use_tool mcp__whisper__add_block toolu_06: deny")).toEqual({
      text: "Not allowed to add a block",
      routine: false,
      tone: "warning",
    });
    expect(say("can_use_tool mcp__browseros__click toolu_07: deny")).toEqual({
      text: "Not allowed to click on a page",
      routine: false,
      tone: "warning",
    });
  });

  test("browser steps are worded and stay in view", () => {
    expect(say("can_use_tool mcp__browseros__navigate_page toolu_08: allow")).toEqual({
      text: "Opened a web page",
      routine: false,
    });
    expect(say("can_use_tool mcp__browseros__get_page_content toolu_09: allow").text).toBe("Read a web page");
    expect(say("can_use_tool mcp__browseros__list_pages toolu_10: allow").text).toBe("Checked the open browser tabs");
  });

  test("an unknown tool is named readably, without the server prefix", () => {
    expect(say("can_use_tool mcp__browseros__drag_and_drop toolu_11: allow")).toEqual({
      text: "Used the browser: drag and drop",
      routine: false,
    });
    expect(say("can_use_tool mcp__whisper__shiny_new_tool toolu_12: allow")).toEqual({
      text: "Used shiny new tool",
      routine: false,
    });
    expect(say("can_use_tool WebSearch toolu_13: deny")).toEqual({
      text: "Not allowed to use WebSearch",
      routine: false,
      tone: "warning",
    });
  });
});

describe("any other line", () => {
  test("is shown as written", () => {
    expect(say("Started on Haiku")).toEqual({ text: "Started on Haiku", routine: false });
  });

  test("never shows a raw tool id or an mcp__ tool name", () => {
    const { text } = say("mcp__browseros__fill: action too large to show in full (25000 bytes, over 20 kB); not asked");
    expect(text).toBe("fill: action too large to show in full (25000 bytes, over 20 kB); not asked");
    expect(say("couldn't sweep saved request toolu_01XyZ: gone").text).toBe("couldn't sweep saved request: gone");
  });
});

describe("a denial with the gate's reason (Agent AI, t6-26)", () => {
  test("the reason follows the words, without the brackets", () => {
    expect(
      say(`can_use_tool mcp__whisper__schedule_job toolu_9: deny ("30 minutes" isn't a form schedule_job takes. Call it again with every: "30m".)`),
    ).toEqual({
      text: `Not allowed to schedule a job: "30 minutes" isn't a form schedule_job takes. Call it again with every: "30m".`,
      routine: false,
      tone: "warning",
    });
  });

  test("a reason in brackets of its own keeps them", () => {
    expect(say("can_use_tool mcp__browseros__click toolu_10: deny (The user said no (twice).)").text).toBe(
      "Not allowed to click on a page: The user said no (twice).",
    );
  });
});

describe("markdown in a line (G10)", () => {
  test("is shown as plain text, line breaks kept", () => {
    const md = [
      "## Done",
      "**Saved** 5 [flashcards](https://example.com/x) to `Notes`, _all_ of them:",
      "- one",
      "* two",
      "1. three",
      "> quoted",
    ].join("\n");
    expect(say(md).text).toBe(
      ["Done", "Saved 5 flashcards to Notes, all of them:", "• one", "• two", "1. three", "quoted"].join("\n"),
    );
  });

  test("code fences and images go, snake_case names and lone stars stay", () => {
    const md = ["```js", "run()", "```", "![chart](a.png) for list_notes, 2 * 3"].join("\n");
    expect(say(md).text).toBe(["run()", "chart for list_notes, 2 * 3"].join("\n"));
  });

  test("a denial reason is plain text too", () => {
    expect(say("can_use_tool mcp__whisper__write_note toolu_11: deny (**Too long**: see `body`.)").text).toBe(
      "Not allowed to save a note: Too long: see body.",
    );
  });
});

describe("the request chip's tool name", () => {
  test("says what the action does, never the mcp__ name", () => {
    const label = (tool: string) => toolLabel(tool, i18n.t.bind(i18n));
    expect(label("mcp__browseros__fill")).toBe("Fill in a form field");
    expect(label("mcp__browseros__click")).toBe("Click on a page");
    expect(label("mcp__whisper__write_note")).toBe("Save a note");
    expect(label("mcp__whisper__schedule_job")).toBe("Schedule a job");
    expect(label("mcp__browseros__drag_and_drop")).toBe("Use the browser: drag and drop");
    expect(label("mcp__other__do_thing")).toBe("Use do thing");
  });

  // #11 live test F3: the live BrowserOS build's short tool names read in words, not "Use the browser: tabs".
  test("the live browser's own tool names say what they do", () => {
    const label = (tool: string) => toolLabel(tool, i18n.t.bind(i18n));
    // The words match Agent AI's own summaries for these tools (its list of the installed build's 24).
    expect(label("mcp__browseros__tabs")).toBe("Change the browser’s tabs");
    expect(label("mcp__browseros__navigate")).toBe("Open a web page");
    for (const read of ["snapshot", "read"]) expect(label(`mcp__browseros__${read}`)).toBe("Read a web page");
    expect(label("mcp__browseros__screenshot")).toBe("Take a screenshot");
    expect(label("mcp__browseros__grep")).toBe("Search the page");
    expect(label("mcp__browseros__history")).toBe("Read your browsing history");
    expect(label("mcp__browseros__handle_auth_failure")).toBe("Sign in to a connected app");
    expect(describeLog("auto (reading): read {}", i18n.t.bind(i18n)).text).not.toContain("Use the browser");
    expect(describeLog("can_use_tool mcp__browseros__tabs toolu_1: deny (The user said no)", i18n.t.bind(i18n)).text).toBe(
      "Not allowed to change the browser’s tabs: The user said no",
    );
  });

  test("every tool the installed BrowserOS exposes has its own words in a chip, a done line and a denial", () => {
    const t = i18n.t.bind(i18n);
    const LIVE = ["tabs", "tab_groups", "windows", "navigate", "snapshot", "read", "grep", "diff", "screenshot", "pdf", "wait", "act", "download", "upload", "history", "evaluate", "run", "connector_mcp_servers", "execute_action", "discover_server_categories_or_actions", "get_category_actions", "get_action_details", "search_documentation", "handle_auth_failure"];
    expect(LIVE).toHaveLength(24);
    for (const name of LIVE) {
      const tool = `mcp__browseros__${name}`;
      expect([name, toolLabel(tool, t)]).not.toEqual([name, expect.stringContaining("Use the browser")]);
      expect([name, describeLog(`can_use_tool ${tool} toolu_1: allow`, t).text]).not.toEqual([name, expect.stringContaining("Used the browser")]);
      expect([name, describeLog(`can_use_tool ${tool} toolu_1: deny`, t).text]).not.toEqual([name, expect.stringContaining("use the browser")]);
    }
  });

  test("a bare tool name is looked up the same way", () => {
    const label = (tool: string) => toolLabel(tool, i18n.t.bind(i18n));
    expect(label("click")).toBe("Click on a page");
    expect(label("fill")).toBe("Fill in a form field");
    expect(label("write_note")).toBe("Save a note");
    expect(label("WebSearch")).toBe("Use WebSearch");
  });
});

describe("t6-32 (decision 71): actions the agent took on its own", () => {
  test("an auto line is worded, with no JSON and no rule id", () => {
    expect(say('auto (reversible_click): click {"page":1,"element":4}')).toEqual({
      text: "Clicked on a page (on its own)",
      routine: false,
    });
    const opened = say('auto (opening_page): navigate_page {"url":"https://www.example.com/a?b=1"}');
    expect(opened).toEqual({ text: "Opened a web page (on its own)", routine: false });
  });

  test("typed text and other input never shows", () => {
    const line = say('auto (reversible_typing): fill {"page":1,"element":7,"text":"my secret draft"}');
    expect(line.text).toBe("Filled in a form field (on its own)");
    expect(line.text).not.toContain("secret");
  });

  // Decision 79: every page script asks now; one that ran on its own (older history) can have read,
  // changed or sent anything, so it shows with the main steps, never behind Show every step.
  test("a script that ran on its own is never hidden as routine", () => {
    expect(say('auto (read_only_script): evaluate_script {"page":1,"expression":"document.title"}')).toEqual({
      text: "Ran a script on a page (on its own)",
      routine: false,
    });
  });

  test("a browser tool the UI doesn't know is named readably", () => {
    expect(say("auto (reversible_click): drag_and_drop {}").text).toBe("Used the browser: drag and drop (on its own)");
  });

  test("the gate's own allow line for an auto action is routine, so the action shows once", () => {
    expect(say("can_use_tool mcp__browseros__click toolu_01: allow (auto: reversible_click)")).toEqual({
      text: "Clicked on a page",
      routine: true,
    });
  });
});

describe("ruleWords: why an action asks (RequestRow.rule)", () => {
  const why = (id: string | null) => ruleWords(id, i18n.t.bind(i18n));
  test("each rule id reads as a reason", () => {
    expect(why("sends_to_people")).toBe("Asks because it sends something to other people.");
    expect(why("money")).toBe("Asks because it spends or moves money.");
    expect(why("unknown_element")).toBe("Asks because Tellwright couldn’t identify what it acts on.");
    expect(why("repeating_job")).toBe("Asks because it sets up a job that runs later on its own.");
  });

  // Agent AI 06e6cb9 (the lead's ruling on the #10 P0): the user's browsing history is private and
  // would go to the model, so reading it asks.
  test("reading the browsing history says why it asks", () => {
    expect(why("browsing_history")).toBe("Asks because it would read your browsing history.");
  });

  // Decisions 82 and 83 (Agent AI's browse security fix): four new reasons, each in plain words.
  test("typing into a site the user didn't name says why it asks (decision 82)", () => {
    expect(why("types_into_unnamed_site")).toBe("Asks because it would type into a site you didn’t name.");
  });

  // vc-dfp-L1: it counts the job's actions on sites the user didn't name, not only sites opened.
  test("a job doing a lot on sites the user didn't name says why it asks (decision 82)", () => {
    expect(why("many_unnamed_sites")).toBe("Asks because this job has done a lot on sites you didn’t name.");
  });

  test("an address on this computer or the home network says why it asks, typed or not (decision 83)", () => {
    expect(why("local_address")).toBe("Asks because the address is on this computer or your home network.");
  });

  test("an insecure address, after its secure version failed, says why it asks (decision 83)", () => {
    expect(why("insecure_link")).toBe("Asks because the page isn’t on a secure connection.");
  });

  // vc-dfp-L1: it also fires for a redirect page or a local address, not only a page anyone can write.
  test("landing on a page that could send data elsewhere says why the job paused (decision 83)", () => {
    expect(why("landed_on_user_content")).toBe("Asks because it landed on a page that could send your data elsewhere.");
  });

  test("a page whose address Tellwright can't tell says why it asks", () => {
    expect(why("unknown_page")).toBe("Asks because it couldn’t tell which page this is.");
  });

  test("every ask rule id in Agent AI's RULE table has its own words, never the fallback", () => {
    const ids = ["sends_to_people", "money", "deletes", "account_settings", "upload", "download", "form_submit", "confirms", "unknown_element", "unknown_page", "unknown_action", "outside_whisper", "existing_document", "pinned_block", "repeating_job", "page_script", "sends_data_in_link", "browsing_history", "types_into_unnamed_site", "many_unnamed_sites", "local_address", "insecure_link", "landed_on_user_content"];
    for (const id of ids) expect([id, why(id)]).not.toEqual([id, why("brand_new_rule")]);
  });

  test("a pinned block says why it asks (d326)", () => {
    expect(why("pinned_block")).toBe("Asks because the block is pinned.");
  });

  test("a page script says why it always asks (decision 79)", () => {
    expect(why("page_script")).toBe("Asks because a script can read or change anything on the page, and send it elsewhere.");
  });

  test("an unknown id gets a plain reason, never the id; no rule says nothing", () => {
    expect(why("brand_new_rule")).toBe("Asks because it’s an action that needs your OK.");
    expect(why(null)).toBeNull();
    expect(why("")).toBeNull();
  });
});

describe("t6-31 (VC L4): reading and Tellwright's own auto steps are routine in the log", () => {
  test("auto (reading) and auto (whisper) wait behind Show every step", () => {
    expect(say('auto (reading): get_page_content {"page":1}').routine).toBe(true);
    expect(say('auto (whisper): add_block {"tab":"Recipes"}').routine).toBe(true);
    expect(say('auto (reversible_click): click {"page":1,"element":4}').routine).toBe(false);
  });
});

// vc-dfp-L3: an activity line shows no hidden or direction controls.
describe("describeLog: no hidden or direction controls", () => {
  test("a free-text line is cleaned", () => {
    expect(describeLog("Read \u202Emoc.knab", i18n.t.bind(i18n)).text).toBe("Read moc.knab");
  });
});
