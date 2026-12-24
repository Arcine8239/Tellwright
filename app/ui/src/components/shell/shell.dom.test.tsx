// @vitest-environment happy-dom
// The "One line" shell: five sections with work mode as a line at the foot, settings in two panes with
// a search box, and the Ctrl+K command bar. Every page the old sidebar reached is still reachable.
import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

const h = vi.hoisted(() => ({
  work: null as ((e: { payload: unknown }) => void) | null,
  invoked: [] as [string, unknown][],
  workState: "Off" as string | undefined,
  words: [] as { id: number; text: string; heard: string[] }[],
  hits: [] as { meeting_id: number; title: string; field: string; snippet: string }[],
  textFails: false,
  settings: { debug_mode: false } as Record<string, unknown>,
  meetings: [] as { id: number; title: string; started_at: string; status?: string }[],
  badge: 0,
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: (name: string, cb: (e: { payload: unknown }) => void) => {
    if (name === "work-mode") h.work = cb;
    return Promise.resolve(() => {});
  },
  emit: () => Promise.resolve(),
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (cmd: string, args?: unknown) => {
    h.invoked.push([cmd, args]);
    if (cmd === "text_search") return h.textFails ? Promise.reject("database is locked") : Promise.resolve(h.hits);
    return Promise.resolve(cmd === "work_mode_state" ? h.workState : null);
  },
}));
vi.mock("@/bindings", () => ({
  commands: {
    meetingList: async () => ({ status: "ok", data: h.meetings }),
    wordsList: async () => ({ status: "ok", data: h.words }),
    meetingStart: async () => {
      h.invoked.push(["meeting_start", undefined]);
      return { status: "ok", data: 77 };
    },
    meetingStop: async () => {
      h.invoked.push(["meeting_stop", undefined]);
      return { status: "ok", data: 77 };
    },
  },
  events: {},
}));
vi.mock("@/hooks/useSettings", () => ({ useSettings: () => ({ settings: h.settings }) }));
vi.mock("@/agent/badge", () => ({
  useAgentBadgeParts: () => ({ count: h.badge, parts: null }),
  badgeWords: (_t: unknown, count: number) => (count > 0 ? `${count} things need you` : ""),
}));
// The pages themselves are not under test; the sidebar only needs their names.
vi.mock("@/components/settings", () => ({
  GeneralSettings: () => null,
  AboutSettings: () => null,
}));
vi.mock("@/app/routes/dictation", () => ({ DictationRoute: () => null }));
vi.mock("@/app/routes/meetings", () => ({ MeetingsRoute: () => null }));
vi.mock("@/app/routes/agent", () => ({ AgentRoute: () => null }));
vi.mock("@/app/routes/dashboard", () => ({ DashboardRoute: () => null }));

import { Sidebar, type SidebarSection } from "@/components/Sidebar";
import { registerSectionOpener } from "@/app/sectionNav";
import { takeParkedMeeting } from "@/app/meetings/alerts";
import { SettingsFrame } from "./SettingsFrame";
import { SettingsHome } from "./SettingsHome";
import { SETTING_NAMES } from "./settingsIndex";
import { CommandBar } from "./CommandBar";
import { registerNewChat } from "./newChat";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

beforeAll(async () => {
  await i18n.use(initReactI18next).init({ lng: "en", resources: { en: { translation: en } } });
});

let root: Root;
let host: HTMLDivElement;
let opened: [string, string | undefined][];
let forget: () => void;

beforeEach(() => {
  h.work = null;
  h.invoked = [];
  h.workState = "Off";
  h.words = [];
  h.hits = [];
  h.textFails = false;
  h.settings = { debug_mode: false };
  h.meetings = [];
  h.badge = 0;
  opened = [];
  forget = registerSectionOpener((s, p) => void opened.push([s, p]));
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  forget();
});

/** Past the pause before meeting text is searched. */
const rest = () => act(() => new Promise<void>((done) => setTimeout(done, 200)));

const show = async (el: ReactElement) => {
  await act(async () => root.render(el));
};
const all = <T extends Element>(q: string) => [...document.querySelectorAll<T>(q)];
const button = (name: string) => all<HTMLButtonElement>("button").find((b) => b.textContent?.trim() === name);
// An entry of the menu by its words: the pill says the current page, so button() may find that first.
const entry = (name: string) =>
  all<HTMLButtonElement>('nav[aria-label="Sections"] .sidebar-item').find((b) => b.textContent?.trim() === name)!;
const click = async (el: Element) => {
  await act(async () => (el as HTMLElement).click());
};
const type = async (input: HTMLInputElement, value: string) => {
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
};
const press = async (target: EventTarget, key: string, extra: KeyboardEventInit = {}) => {
  const e = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...extra });
  await act(async () => void target.dispatchEvent(e));
  return e;
};

const sidebar = (active: SidebarSection, onChange: (s: SidebarSection) => void = () => {}) => (
  <Sidebar activeSection={active} onSectionChange={onChange} />
);
const entries = () => all<HTMLButtonElement>('nav[aria-label="Sections"] .sidebar-item').map((b) => b.textContent);
const current = () => all('nav[aria-label="Sections"] [aria-current="page"]').map((b) => b.textContent);

// Stand-in words for what surrounds the parts under test.
const PAGE_BODY = "page body";
const BEFORE = "before";
const CARD = "card";

vi.mock("../settings/ai/AiModels", () => ({ AiModelsSettings: () => null }));

describe("the sidebar", () => {
  it("has the five sections", async () => {
    await show(sidebar("dashboard"));
    expect(entries()).toEqual(["Dashboard", "Meetings", "Dictation", "Agent", "Settings"]);
    expect(current()).toEqual(["Dashboard"]);
  });

  it("marks Settings on its home and on any settings page", async () => {
    for (const page of ["settings", "general", "debug", "about"] as SidebarSection[]) {
      await show(sidebar(page));
      expect(current()).toEqual(["Settings"]);
    }
  });

  it("Settings opens the Settings home, from anywhere", async () => {
    const asked: SidebarSection[] = [];
    await show(sidebar("dashboard", (s) => asked.push(s)));
    await click(entry("Settings"));
    await show(sidebar("debug", (s) => asked.push(s)));
    await click(entry("Settings"));
    expect(asked).toEqual(["settings", "settings"]);
  });
});

describe("the menu", () => {
  const pill = () => document.querySelector<HTMLButtonElement>(".shell-menu__pill")!;
  const nav = () => document.querySelector('nav[aria-label="Sections"]')!;

  it("is closed to start: the pill names the page and nothing inside can be reached", async () => {
    await show(sidebar("meetings"));
    expect(pill().textContent).toBe("Meetings");
    expect(pill().getAttribute("aria-expanded")).toBe("false");
    expect(nav().hasAttribute("inert")).toBe(true);
    expect(pill().getAttribute("aria-label")).toBe("Menu, Meetings. Work mode: Off");
  });

  const jobs = () => document.querySelector<HTMLButtonElement>(".shell-menu__jobs");

  it("keeps the agent's count apart from another page's name: the nib and number go to the agent", async () => {
    h.badge = 3;
    for (const page of ["meetings", "dictation", "settings", "general"] as SidebarSection[]) {
      const asked: SidebarSection[] = [];
      await show(sidebar(page, (s) => asked.push(s)));
      expect(pill().querySelector(".shell-count")).toBeNull();
      expect(pill().getAttribute("aria-label")).not.toContain("need");
      expect(jobs()!.getAttribute("aria-label")).toBe("3 agent jobs need you");
      expect(jobs()!.textContent).toBe("3");
      expect(jobs()!.querySelector(".w-mark")).not.toBeNull();
      await click(jobs()!);
      expect(asked).toEqual(["agent"]);
      expect(document.activeElement).toBe(pill());
    }
    h.badge = 1;
    await show(sidebar("meetings"));
    expect(jobs()!.getAttribute("aria-label")).toBe("1 agent job needs you");
  });

  it("the Agent and Home pages keep the count on the pill; nothing waiting shows none", async () => {
    h.badge = 3;
    for (const page of ["agent", "dashboard"] as SidebarSection[]) {
      await show(sidebar(page));
      expect(jobs()).toBeNull();
      expect(pill().querySelector(".shell-count")!.textContent).toBe("3");
      expect(pill().getAttribute("aria-label")).toContain("3 things need you");
    }
    h.badge = 0;
    await show(sidebar("meetings"));
    expect(jobs()).toBeNull();
    expect(pill().querySelector(".shell-count")).toBeNull();
  });

  it("is its tile alone while the page under it is scrolled", async () => {
    await show(sidebar("meetings"));
    const menu = document.querySelector<HTMLElement>(".shell-menu")!;
    const page = document.body.appendChild(document.createElement("div"));
    const scrollTo = async (top: number) => {
      Object.defineProperty(page, "scrollTop", { value: top, configurable: true });
      await act(async () => {
        page.dispatchEvent(new Event("scroll"));
      });
    };
    expect(menu.hasAttribute("data-compact")).toBe(false);
    await scrollTo(200);
    expect(menu.getAttribute("data-compact")).toBe("true");
    await scrollTo(0);
    expect(menu.hasAttribute("data-compact")).toBe(false);
    page.remove();
  });

  it("Ctrl+B opens it on the current page; Escape closes and gives the pill the focus", async () => {
    await show(sidebar("meetings"));
    await press(document.body, "b", { ctrlKey: true });
    expect(pill().getAttribute("aria-expanded")).toBe("true");
    expect(nav().hasAttribute("inert")).toBe(false);
    expect(document.activeElement!.textContent).toBe("Meetings");
    await press(document.activeElement!, "Escape");
    expect(pill().getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement).toBe(pill());
  });

  it("Ctrl+B never opens it over a card asking for a yes", async () => {
    await show(sidebar("meetings"));
    const card = document.body.appendChild(document.createElement("div"));
    card.setAttribute("role", "alertdialog");
    await press(document.body, "b", { ctrlKey: true });
    card.remove();
    expect(pill().getAttribute("aria-expanded")).toBe("false");
  });

  it("a press outside closes it", async () => {
    await show(sidebar("meetings"));
    await click(pill());
    await click(document.querySelector(".shell-veil")!);
    expect(pill().getAttribute("aria-expanded")).toBe("false");
    expect(document.querySelector(".shell-veil")).toBeNull();
  });

  it("a choice switches at once, then the menu folds", async () => {
    const asked: SidebarSection[] = [];
    await show(sidebar("meetings", (s) => asked.push(s)));
    await click(pill());
    await click(entry("Dictation"));
    expect(asked).toEqual(["dictation"]);
    await act(() => new Promise<void>((done) => setTimeout(done, 260)));
    expect(pill().getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement).toBe(pill());
  });

  it("the closed pill says work mode turned on", async () => {
    await show(sidebar("meetings"));
    await act(async () => h.work!({ payload: { state: "On", error: null } }));
    expect(document.querySelector(".shell-menu__work")!.getAttribute("data-state")).toBe("On");
    expect(pill().title).toBe("Work mode: On");
  });

  it("says Work mode beside its dot only while it is on; off shows nothing", async () => {
    await show(sidebar("meetings"));
    const emit = async (state: string, error: string | null = null) => {
      await act(async () => h.work!({ payload: { state, error } }));
    };
    const dot = () => document.querySelector(".shell-menu__work");
    await emit("Off");
    expect(dot()).toBeNull();
    expect(pill().textContent).toBe("Meetings");
    await emit("On");
    expect(dot()!.getAttribute("data-state")).toBe("On");
    expect(pill().textContent).toBe("MeetingsWork mode");
    await emit("Loading");
    expect(dot()!.getAttribute("data-state")).toBe("Loading");
    expect(pill().textContent).toBe("Meetings");
    // A start that failed keeps its red dot: it is not "off".
    await emit("Off", "No model");
    expect(dot()!.getAttribute("data-state")).toBe("failed");
    expect(pill().textContent).toBe("Meetings");
  });
});

describe("work mode at the foot", () => {
  const foot = () => document.querySelector<HTMLButtonElement>(".shell-work")!;
  const state = () => foot().querySelector(".w-line")?.getAttribute("data-state");
  const emit = async (s: string) => {
    await act(async () => h.work!({ payload: { state: s, error: null } }));
  };

  it("off says Off, with no dot and no moving line", async () => {
    await show(sidebar("dashboard"));
    expect(foot().textContent).toContain("Work mode");
    expect(foot().textContent).toContain("Off");
    expect(state()).toBeUndefined();
    expect(foot().querySelector(".shell-work__dot")).toBeNull();
  });

  it("loading moves, on has the live dot, and both are said in words", async () => {
    await show(sidebar("dashboard"));
    await emit("Loading");
    expect(state()).toBe("thinking");
    expect(foot().textContent).toContain("Turning on");
    await emit("On");
    expect(state()).toBeUndefined();
    expect(foot().textContent).toContain("On");
    expect(foot().querySelector(".shell-work__dot")).not.toBeNull();
  });

  it("starts from what the core says", async () => {
    h.workState = "On";
    await show(sidebar("dashboard"));
    expect(foot().querySelector(".shell-work__dot")).not.toBeNull();
  });

  it("is the switch: off turns on, on turns off, and it moves only when the core says so", async () => {
    await show(sidebar("dashboard"));
    expect(foot().getAttribute("role")).toBe("switch");
    expect(foot().getAttribute("aria-checked")).toBe("false");
    await click(foot());
    expect(h.invoked).toContainEqual(["work_mode_set", { on: true }]);
    expect(foot().getAttribute("aria-checked")).toBe("false");
    await emit("On");
    expect(foot().getAttribute("aria-checked")).toBe("true");
    await click(foot());
    expect(h.invoked).toContainEqual(["work_mode_set", { on: false }]);
  });

  it("says when it did not start, and pressing again tries again", async () => {
    await show(sidebar("dashboard"));
    await act(async () => h.work!({ payload: { state: "Off", error: "models/gemma.gguf not found" } }));
    expect(foot().textContent).toContain("Didn't start");
    expect(foot().textContent).toContain("gemma.gguf not found");
    await emit("Loading");
    expect(foot().textContent).not.toContain("Didn't start");
  });

  it("a page opened during a load says turning on, not on", async () => {
    h.workState = "Loading";
    await show(sidebar("dashboard"));
    expect(foot().textContent).toContain("Turning on");
    expect(foot().querySelector(".shell-work__dot")).toBeNull();
  });

  it("with the state unknown it opens Dictation › Models and work mode instead of guessing", async () => {
    h.workState = undefined;
    await show(sidebar("dashboard"));
    await click(foot());
    expect(opened).toEqual([["dictation", "models"]]);
    expect(h.invoked.map((c) => c[0])).not.toContain("work_mode_set");
  });
});

describe("the Settings home", () => {
  const home = (onOpen: (s: SidebarSection) => void = () => {}) => <SettingsHome onOpen={onOpen} />;
  const rows = () => all<HTMLButtonElement>('nav[aria-label="Settings"] button');
  const pages = () => rows().map((b) => b.querySelector(".w-row__title")?.textContent);
  const search = () => document.querySelector<HTMLInputElement>('input[type="search"]')!;

  it("lists the pages the settings turn on and opens one", async () => {
    const asked: SidebarSection[] = [];
    await show(home((s) => asked.push(s)));
    expect(pages()).toEqual(["General", "AI models", "About"]);
    await click(rows()[1]);
    expect(asked).toEqual(["aimodels"]);
    h.settings = { debug_mode: true };
    await show(home());
    expect(pages()).toEqual(["General", "AI models", "Debug", "About"]);
  });

  it("a search for the tray icon, or for the old Advanced page, finds General", async () => {
    await show(home());
    await type(search(), "tray");
    expect(pages()).toEqual(["General"]);
    await type(search(), "Advanced");
    expect(pages()).toEqual(["General"]);
  });

  it("search keeps the pages that hold a matching setting, and names it", async () => {
    await show(home());
    await type(search(), "micro");
    expect(pages()).toEqual(["General"]);
    expect(rows()[0].querySelector(".w-row__sub")!.textContent).toContain("Microphone");
    await type(search(), "zzzz");
    expect(pages()).toEqual([]);
    expect(document.body.textContent).toContain("No settings match.");
    await type(search(), "");
    expect(pages()).toEqual(["General", "AI models", "About"]);
  });

  it("every name in the search index is a string Tellwright has", () => {
    const missing = Object.values(SETTING_NAMES)
      .flat()
      .filter((key) => !i18n.exists(key));
    expect(missing).toEqual([]);
  });

  it("the search box has a name", async () => {
    await show(home());
    expect(search().getAttribute("aria-label")).toBe("Search settings");
  });

  it("a settings page has the way back above it", async () => {
    let back = 0;
    await show(
      <SettingsFrame onBack={() => back++}>
        <p>{PAGE_BODY}</p>
      </SettingsFrame>,
    );
    expect(document.body.textContent).toContain("page body");
    await click(document.querySelector('[aria-label="Back to Settings"]')!);
    expect(back).toBe(1);
  });
});

describe("the command bar", () => {
  const dialog = () => document.querySelector<HTMLElement>('[role="dialog"]');
  const input = () => dialog()!.querySelector<HTMLInputElement>("input")!;
  const options = () => all<HTMLElement>('[role="option"]').map((o) => o.querySelector("span")?.textContent);
  const picked = () => document.querySelector('[role="option"][aria-selected="true"] span')?.textContent;
  const open = async () => press(document.body, "k", { ctrlKey: true });

  it("Ctrl+K opens it with the box focused; Escape closes and gives focus back", async () => {
    await show(
      <>
        <button type="button">{BEFORE}</button>
        <CommandBar />
      </>,
    );
    button("before")!.focus();
    const e = await open();
    expect(e.defaultPrevented).toBe(true);
    expect(dialog()).not.toBeNull();
    expect(document.activeElement).toBe(input());
    await press(input(), "Escape");
    expect(dialog()).toBeNull();
    expect(document.activeElement).toBe(button("before"));
  });

  it("typing the old Advanced page's name lists General", async () => {
    await show(<CommandBar />);
    await open();
    await type(input(), "advanced");
    expect(options()).toContain("General");
  });

  it("a click on the bar's own padding leaves the focus in the box, so Escape still closes it", async () => {
    await show(<CommandBar />);
    await open();
    const down = new MouseEvent("mousedown", { bubbles: true, cancelable: true });
    await act(async () => void document.querySelector(".shell-bar__box")!.dispatchEvent(down));
    expect(down.defaultPrevented).toBe(true);
    const inBox = new MouseEvent("mousedown", { bubbles: true, cancelable: true });
    await act(async () => void input().dispatchEvent(inBox));
    expect(inBox.defaultPrevented).toBe(false);
  });

  it("after a pick the focus goes to the page's title, so it is read out", async () => {
    await show(
      <>
        <div data-testid="page">
          <h1>{PAGE_BODY}</h1>
        </div>
        <CommandBar />
      </>,
    );
    await open();
    await type(input(), "dashboard");
    await press(input(), "Enter");
    await act(() => new Promise((r) => setTimeout(r, 40)));
    const title = document.querySelector("h1")!;
    expect(document.activeElement).toBe(title);
    expect(title.getAttribute("tabindex")).toBe("-1");
  });

  const lines = () => all<HTMLElement>('[role="option"]').map((o) => o.querySelector("span")!.textContent);

  it("finds your words by what they say or sound like, newest first, eight at most", async () => {
    h.words = Array.from({ length: 11 }, (_, i) => ({ id: i + 1, text: `Kubernetes ${i + 1}`, heard: ["cooper netties"] }));
    await show(<CommandBar />);
    await open();
    await type(input(), "netties");
    expect(lines()).toEqual([11, 10, 9, 8, 7, 6, 5, 4].map((n) => `Kubernetes ${n}`));
  });

  it("starts meeting notes with the button's command, and offers stop while one records", async () => {
    h.meetings = [];
    await show(<CommandBar />);
    await open();
    await type(input(), "meeting notes");
    expect(lines()).toEqual(["Start meeting notes"]);
    await press(input(), "Enter");
    expect(h.invoked.filter((c) => c[0] === "meeting_start")).toHaveLength(1);
  });

  it("while one records it offers stop, not start", async () => {
    h.meetings = [{ id: 7, title: "Payments retry review", started_at: "2026-12-20T10:00:00Z", status: "recording" }];
    await show(<CommandBar />);
    await open();
    await type(input(), "meeting notes");
    expect(lines()).toEqual(["Stop meeting notes"]);
    await press(input(), "Enter");
    expect(h.invoked.filter((c) => c[0] === "meeting_stop")).toHaveLength(1);
  });

  it("new agent chat reaches the chat page, even one that mounts after the pick", async () => {
    await show(<CommandBar />);
    await open();
    await type(input(), "new agent chat");
    await press(input(), "Enter");
    let started = 0;
    const off = registerNewChat(() => started++);
    expect(started).toBe(1);
    off();
  });

  it("adds what meetings' notes and transcripts say, after typing rests, one search for it", async () => {
    h.hits = [
      { meeting_id: 4, title: "Retry review", field: "title", snippet: "Retry review" },
      { meeting_id: 4, title: "Retry review", field: "transcript", snippet: "…retry the payment twice…" },
      { meeting_id: 5, title: "", field: "notes", snippet: "retry budget" },
    ];
    await show(<CommandBar />);
    await open();
    await type(input(), "ret");
    await type(input(), "retry");
    await rest();
    expect(h.invoked.filter((c) => c[0] === "text_search")).toEqual([["text_search", { query: "retry", limit: 8 }]]);
    const said = all<HTMLElement>('[role="option"][data-said]').map((o) => [...o.children].map((c) => c.textContent));
    expect(said).toEqual([
      ["Untitled meeting", "In notes", "retry budget"],
      ["Retry review", "In transcript", "\u2026retry the payment twice\u2026"],
    ]);
  });

  it("says so when notes and transcripts can't be searched", async () => {
    h.textFails = true;
    await show(<CommandBar />);
    await open();
    await type(input(), "retry");
    await rest();
    expect(dialog()!.textContent).toContain("Couldn't search notes and transcripts.");
  });

  it("leaves Ctrl+K to whoever already took it (a keybind being captured)", async () => {
    await show(<CommandBar />);
    const e = new KeyboardEvent("keydown", { key: "k", ctrlKey: true, bubbles: true, cancelable: true });
    e.preventDefault();
    await act(async () => void document.body.dispatchEvent(e));
    expect(dialog()).toBeNull();
  });

  it("stays shut while another dialog is up, so it never covers a safety card", async () => {
    await show(
      <>
        <div role="dialog" aria-modal="true">
          {CARD}
        </div>
        <CommandBar />
      </>,
    );
    await open();
    expect(all('[role="dialog"]')).toHaveLength(1);
  });

  it("filters as you type and runs the picked line with the keyboard", async () => {
    await show(<CommandBar />);
    await open();
    expect(options()).toContain("Meetings");
    await type(input(), "your words");
    expect(options()).toEqual(["Your words"]);
    await press(input(), "Enter");
    expect(opened).toEqual([["dictation", "words"]]);
    expect(dialog()).toBeNull();
  });

  it("arrow keys move the pick and the box says which one is picked", async () => {
    await show(<CommandBar />);
    await open();
    const first = picked();
    await press(input(), "ArrowDown");
    expect(picked()).not.toBe(first);
    const id = input().getAttribute("aria-activedescendant")!;
    expect(document.getElementById(id)!.getAttribute("aria-selected")).toBe("true");
    await press(input(), "ArrowUp");
    expect(picked()).toBe(first);
  });

  it("finds a meeting by its title and opens it", async () => {
    h.meetings = [{ id: 7, title: "Payments retry review", started_at: "2026-12-20T10:00:00Z" }];
    await show(<CommandBar />);
    await open();
    await type(input(), "retry");
    expect(options()).toEqual(["Payments retry review"]);
    await press(input(), "Enter");
    expect(opened).toEqual([["meetings", undefined]]);
    expect(takeParkedMeeting()).toBe(7);
  });

  it("finds a setting by name and opens its page", async () => {
    await show(<CommandBar />);
    await open();
    await type(input(), "microphone");
    await press(input(), "Enter");
    expect(opened).toEqual([["general", undefined]]);
  });

  it("turns work mode on from the bar", async () => {
    await show(<CommandBar />);
    await open();
    await type(input(), "turn on work");
    await press(input(), "Enter");
    expect(h.invoked).toContainEqual(["work_mode_set", { on: true }]);
  });

  it("says when nothing matches, and Enter does nothing", async () => {
    await show(<CommandBar />);
    await open();
    await type(input(), "qqqq");
    await rest();
    expect(dialog()!.textContent).toContain("Nothing found.");
    await press(input(), "Enter");
    expect(opened).toEqual([]);
    expect(dialog()).not.toBeNull();
  });
});
