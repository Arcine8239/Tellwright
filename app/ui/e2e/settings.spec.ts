import { expect, test, type Page } from "@playwright/test";
import { goSection } from "./support/menu";

// The dictation settings tab (t6 D1-SETTINGS, the Design room's "Whisper Settings" boards 1-5)
// against the Vite dev server with Tauri's IPC mocked. The mock serves the settings commands from
// `data`, records each call in `__calls`, and fails a command for as long as it is named in
// `failing` (`heal` clears it). Not "fail once": StrictMode runs each load twice in dev.
interface MockData {
  modes: string[];
  comments: Record<string, { id: number; at: string; draft: string; text: string }[]>;
  rulesheets: Record<string, string>;
  modeTable: { exe: string; title_contains: string; mode: string; priority: number }[];
  keybinds: { action: string; binding: string }[];
  autostart: boolean;
  /** The notes folder (runtime-2's docs_dir_*); "absent" = the core doesn't have the commands yet. */
  docsDir: { path: string; synced: boolean } | "absent";
  /** What the folder picker returns; null = the user cancelled. */
  pickFolder: string | null;
  /** runtime-2's work mode and models commands; undefined = "command not found". */
  workMode?: boolean;
  idle?: string;
  modelsInfo?: Record<string, unknown>;
  /** set_rulesheet answers after 400 ms, to type while it saves. */
  slowSave?: boolean;
  /** What docs_dir_set reports (runtime-2 87be329: per-file copy, never overwrite). */
  copyReport?: { copied: string[]; kept: string[] };
  failing?: Record<string, string>;
}

const DATA: MockData = {
  modes: ["basic", "email"],
  comments: {
    basic: [],
    email: [{ id: 7, at: "2026-11-28T10:00:00Z", draft: "Hey Alex, can we meet", text: "too casual for a client" }],
  },
  rulesheets: { basic: "", email: "- Open with Dear.\n- Sign off with Thanks.\n" },
  modeTable: [
    { exe: "discord.exe", title_contains: "", mode: "chill message", priority: 1 },
    { exe: "chrome.exe", title_contains: "gmail", mode: "email", priority: 2 },
  ],
  // The shipped defaults (t6-20: dictation is ctrl+alt+d), so "Reset to defaults" has nothing to reset.
  keybinds: [
    { action: "dictation", binding: "ctrl+alt+d" },
    { action: "agent", binding: "ctrl+alt+a" },
  ],
  autostart: false,
  docsDir: { path: "C:\\Users\\me\\Whisper", synced: false },
  pickFolder: "D:\\Notes",
};

const SETTINGS = [
  "list_modes",
  "get_comments",
  "delete_comment",
  "get_rulesheet",
  "set_rulesheet",
  "get_mode_table",
  "set_mode_table",
  "get_keybinds",
  "set_keybinds",
  "change_autostart_setting",
  "docs_dir_get",
  "docs_dir_set",
  "docs_dir_open",
  "plugin:dialog|open",
  "work_mode_get",
  "work_mode_set",
  "work_mode_idle_get",
  "work_mode_idle_set",
  "models_info",
];

async function open(page: Page, data: Partial<MockData> = {}) {
  await page.addInitScript(
    ({ d, settings }: { d: MockData; settings: string[] }) => {
      const w = window as unknown as Record<string, unknown> & { __calls: { cmd: string; args: unknown }[] };
      let nextId = 1;
      w.__calls = [];
      const fail: Record<string, string> = { ...(d.failing ?? {}) };
      w.__fail = fail;
      w.__data = d;
      w.__TAURI_OS_PLUGIN_INTERNALS__ = {
        platform: "windows",
        os_type: "windows",
        family: "windows",
        arch: "x86_64",
        eol: "\r\n",
        version: "10.0.26200",
        exe_extension: "exe",
      };
      w.__TAURI_INTERNALS__ = {
        metadata: {
          currentWindow: { label: "main" },
          currentWebview: { windowLabel: "main", label: "main" },
        },
        transformCallback: (cb: unknown) => {
          const id = nextId++;
          w[`_${id}`] = cb;
          return id;
        },
        unregisterCallback: () => {},
        convertFileSrc: (path: string) => path,
        invoke: async (cmd: string, args: Record<string, unknown> = {}) => {
          if (cmd === "get_app_settings") {
            return {
              onboarding_completed: true,
              selected_model: "",
              bindings: {},
              debug_mode: false,
              post_process_enabled: false,
              autostart_enabled: d.autostart,
            };
          }
          if (cmd === "plugin:event|listen") return nextId++;
          // d191: General reads both places of the old dictation history; the core always answers.
          if (cmd === "old_history_get") {
            const none = { history_files: 0, history_bytes: 0, recordings: 0, recording_bytes: 0 };
            return { current: none, earlier: { ...none } };
          }
          // vc-hunt-L8: the autostart switch asks; the fallback [] would read as "portable".
          if (cmd === "is_portable") return false;
          if (!settings.includes(cmd)) return [];
          w.__calls.push({ cmd, args });
          if (fail[cmd]) throw fail[cmd];
          if (cmd.startsWith("docs_dir_") && d.docsDir === "absent") throw `command ${cmd} not found`;
          if (cmd.startsWith("work_mode_") && d.workMode === undefined) throw `command ${cmd} not found`;
          if (cmd === "models_info" && d.modelsInfo === undefined) throw `command ${cmd} not found`;
          const mode = args.mode as string;
          switch (cmd) {
            case "list_modes":
              return d.modes;
            case "get_comments":
              return d.comments[mode] ?? [];
            case "delete_comment":
              d.comments[mode] = (d.comments[mode] ?? []).filter((c) => c.id !== args.id);
              return null;
            case "get_rulesheet":
              return d.rulesheets[mode] ?? "";
            case "set_rulesheet":
              if (d.slowSave) await new Promise((r) => setTimeout(r, 400));
              d.rulesheets[mode] = args.text as string;
              return null;
            case "work_mode_get":
              return d.workMode;
            case "work_mode_set":
              d.workMode = args.on as boolean;
              return null;
            case "work_mode_idle_get":
              return d.idle ?? "30";
            case "work_mode_idle_set":
              d.idle = args.v as string;
              return null;
            case "models_info":
              // A copy, as Tauri sends: the page keeps what it got, and a test changing the data
              // later must not edit React state in place (t6-vf-187).
              return structuredClone(d.modelsInfo);
            case "get_mode_table":
              return d.modeTable;
            case "set_mode_table":
              d.modeTable = args.rows as MockData["modeTable"];
              return null;
            case "get_keybinds":
              return d.keybinds;
            case "set_keybinds":
              d.keybinds = args.binds as MockData["keybinds"];
              return null;
            case "change_autostart_setting":
              d.autostart = args.enabled as boolean;
              return null;
            case "docs_dir_get":
              return d.docsDir;
            case "docs_dir_set": {
              const path = args.path as string;
              d.docsDir = { path, synced: /onedrive/i.test(path) };
              return {
                ...d.docsDir,
                ...(d.copyReport ?? {
                  copied: ["rulesheet/email.md", "rulesheet/basic.md", "rulesheet/notes.md"],
                  kept: [],
                }),
              };
            }
            case "docs_dir_open":
              return null;
            case "plugin:dialog|open":
              return d.pickFolder;
          }
          return null;
        },
      };
    },
    { d: { ...structuredClone(DATA), ...data }, settings: SETTINGS },
  );
  await page.goto("/");
  await goSection(page, "Dictation");
  await expect(page.getByTestId("route-dictation")).toBeVisible();
}

const heal = (page: Page, cmd: string) =>
  page.evaluate((c) => delete (window as unknown as { __fail: Record<string, string> }).__fail[c], cmd);

const calls = (page: Page, cmd: string) =>
  page.evaluate(
    (c) => (window as unknown as { __calls: { cmd: string; args: unknown }[] }).__calls.filter((x) => x.cmd === c).map((x) => x.args),
    cmd,
  );

/** A sub-page, by its row on the Dictation page (from another sub-page, by way of Back). */
const goTo = async (page: Page, name: string) => {
  const back = page.getByTestId("route-dictation").getByRole("button", { name: "Back", exact: true });
  if (await back.count()) await back.click();
  await page.getByRole("navigation", { name: "Dictation settings" }).getByRole("button", { name: new RegExp(`^${name}`) }).click();
};

const modeButton = (page: Page, mode: string) =>
  page.getByRole("list", { name: "Modes" }).getByRole("button", { name: new RegExp(`^${mode}\\b`, "i") });

test.describe("modes and comments", () => {
  test("lists modes with their comment counts", async ({ page }) => {
    await open(page);
    await expect(modeButton(page, "basic")).toContainText("0");
    await expect(modeButton(page, "email")).toContainText("1");
  });

  test("view and delete a comment", async ({ page }) => {
    await open(page);
    await modeButton(page, "email").click();
    await expect(page.getByRole("heading", { level: 1, name: "email" })).toBeVisible();
    const comment = page.getByRole("listitem").filter({ hasText: "too casual for a client" });
    await expect(comment).toContainText("Hey Alex, can we meet");
    await comment.getByRole("button", { name: "Delete" }).click();
    expect(await calls(page, "delete_comment")).toEqual([]);
    await comment.getByRole("button", { name: "Confirm delete" }).click();
    await expect(page.getByText("too casual for a client")).toHaveCount(0);
    expect(await calls(page, "delete_comment")).toEqual([{ mode: "email", id: 7 }]);
  });

  test("a mode with no comments says so", async ({ page }) => {
    await open(page);
    await modeButton(page, "basic").click();
    await expect(page.getByText("No comments for this mode yet.")).toBeVisible();
  });

  test("Open rulesheet goes to that mode's rules", async ({ page }) => {
    await open(page);
    await modeButton(page, "email").click();
    await expect(page.getByText("2 rules")).toBeVisible();
    await page.getByRole("button", { name: "Open rulesheet" }).click();
    await expect(page.getByRole("textbox", { name: "email rules" })).toHaveValue("- Open with Dear.\n- Sign off with Thanks.\n");
  });
});

test.describe("rulesheet", () => {
  test("edit and save a rulesheet", async ({ page }) => {
    await open(page);
    await goTo(page, "Rulesheet");
    await page.getByRole("button", { name: "email" }).click();
    const sheet = page.getByRole("textbox", { name: "email rules" });
    await sheet.fill("- Keep it short.\n");
    await page.getByRole("button", { name: "Save rules" }).click();
    await expect(page.getByText("Saved")).toBeVisible();
    expect(await calls(page, "set_rulesheet")).toEqual([{ mode: "email", text: "- Keep it short.\n" }]);
  });

  test("Revert drops unsaved edits", async ({ page }) => {
    await open(page);
    await goTo(page, "Rulesheet");
    await page.getByRole("button", { name: "email" }).click();
    const sheet = page.getByRole("textbox", { name: "email rules" });
    await sheet.fill("scratch");
    await page.getByRole("button", { name: "Revert" }).click();
    await expect(sheet).toHaveValue("scratch"); // asks first (vf-46b)
    await page.getByRole("button", { name: "Discard my edits" }).click();
    await expect(sheet).toHaveValue("- Open with Dear.\n- Sign off with Thanks.\n");
  });

  test("unsaved edits survive switching modes", async ({ page }) => {
    await open(page);
    await goTo(page, "Rulesheet");
    await page.getByRole("button", { name: "email" }).click();
    await page.getByRole("textbox", { name: "email rules" }).fill("draft rules");
    await page.getByRole("button", { name: "basic" }).click();
    await page.getByRole("button", { name: "email" }).click();
    await expect(page.getByRole("textbox", { name: "email rules" })).toHaveValue("draft rules");
  });
});

test.describe("apps to modes", () => {
  const table = (page: Page) => page.getByRole("table", { name: "Apps and modes" });

  test("shows rules first match first", async ({ page }) => {
    await open(page);
    await goTo(page, "Apps to modes");
    const rows = table(page).getByRole("row");
    await expect(rows.nth(1)).toContainText("chrome.exe");
    await expect(rows.nth(2)).toContainText("discord.exe");
    await expect(rows.nth(2)).toContainText("any");
  });

  test("add a rule", async ({ page }) => {
    await open(page);
    await goTo(page, "Apps to modes");
    await page.getByRole("button", { name: "Add a rule" }).click();
    const app = page.getByRole("textbox", { name: "App" });
    await expect(app).toBeFocused();
    await app.fill("Code.exe");
    await page.getByRole("combobox", { name: "Mode" }).fill("AI prompt");
    await page.getByRole("button", { name: "Add", exact: true }).click();
    expect(await calls(page, "set_mode_table")).toEqual([
      {
        rows: [
          { exe: "chrome.exe", title_contains: "gmail", mode: "email", priority: 3 },
          { exe: "discord.exe", title_contains: "", mode: "chill message", priority: 2 },
          { exe: "Code.exe", title_contains: "", mode: "AI prompt", priority: 1 },
        ],
      },
    ]);
    await expect(table(page)).toContainText("Code.exe");
  });

  test("a rule needs an app or a window title, and a mode", async ({ page }) => {
    await open(page);
    await goTo(page, "Apps to modes");
    await page.getByRole("button", { name: "Add", exact: true }).click();
    await expect(page.getByText("Name an app or a window title.")).toBeVisible();
    await expect(page.getByRole("textbox", { name: "App" })).toBeFocused();
    expect(await calls(page, "set_mode_table")).toEqual([]);
  });

  test("remove a rule", async ({ page }) => {
    await open(page);
    await goTo(page, "Apps to modes");
    await page.getByRole("button", { name: "Remove the discord.exe rule" }).click();
    expect(await calls(page, "set_mode_table")).toEqual([]); // asks first (vf-46b)
    await page.getByRole("button", { name: "Confirm remove" }).click();
    expect(await calls(page, "set_mode_table")).toEqual([
      { rows: [{ exe: "chrome.exe", title_contains: "gmail", mode: "email", priority: 1 }] },
    ]);
  });

  test("no rules yet", async ({ page }) => {
    await open(page, { modeTable: [] });
    await goTo(page, "Apps to modes");
    await expect(page.getByText("No apps mapped yet.")).toBeVisible();
  });
});

test.describe("keybinds", () => {
  const row = (page: Page, action: string) =>
    page.getByRole("list", { name: "Keybinds" }).getByRole("listitem").filter({ hasText: action });

  test("change a keybind", async ({ page }) => {
    await open(page);
    await goTo(page, "Keybinds");
    await row(page, "Dictation").getByRole("button", { name: "Change" }).click();
    await expect(row(page, "Dictation")).toContainText("Press the new keys… Esc to keep Ctrl+Alt+D");
    await page.keyboard.press("Control+Shift+KeyD");
    expect(await calls(page, "set_keybinds")).toEqual([
      {
        binds: [
          { action: "dictation", binding: "ctrl+shift+d" },
          { action: "agent", binding: "ctrl+alt+a" },
        ],
      },
    ]);
    await expect(row(page, "Dictation").getByRole("img", { name: "Ctrl plus Shift plus D" })).toBeVisible();
  });

  test("Escape or Cancel keeps the old keybind", async ({ page }) => {
    await open(page);
    await goTo(page, "Keybinds");
    await row(page, "Dictation").getByRole("button", { name: "Change" }).click();
    await page.keyboard.press("Escape");
    await expect(row(page, "Dictation").getByRole("button", { name: "Change" })).toBeVisible();
    await row(page, "Dictation").getByRole("button", { name: "Change" }).click();
    await row(page, "Dictation").getByRole("button", { name: "Cancel" }).click();
    await expect(row(page, "Dictation").getByRole("img", { name: "Ctrl plus Alt plus D" })).toBeVisible();
    expect(await calls(page, "set_keybinds")).toEqual([]);
  });

  test("another Tellwright keybind's combo is refused", async ({ page }) => {
    await open(page);
    await goTo(page, "Keybinds");
    await row(page, "Dictation").getByRole("button", { name: "Change" }).click();
    await page.keyboard.press("Control+Alt+KeyA");
    await expect(page.getByRole("alert")).toContainText("Agent already uses Ctrl + Alt + A.");
    expect(await calls(page, "set_keybinds")).toEqual([]);
  });

  test("a combo needs Ctrl or Alt", async ({ page }) => {
    await open(page);
    await goTo(page, "Keybinds");
    await row(page, "Dictation").getByRole("button", { name: "Change" }).click();
    await page.keyboard.press("Shift+KeyD");
    await expect(page.getByRole("alert")).toContainText("A combo needs Ctrl or Alt plus one more key.");
    expect(await calls(page, "set_keybinds")).toEqual([]);
  });

  test("a combo Windows refuses shows the reason and keeps the old one", async ({ page }) => {
    await open(page, { failing: { set_keybinds: "Ctrl+Shift+D is taken by Zoom" } });
    await goTo(page, "Keybinds");
    await row(page, "Dictation").getByRole("button", { name: "Change" }).click();
    await page.keyboard.press("Control+Shift+KeyD");
    await expect(page.getByRole("alert")).toContainText("Ctrl+Shift+D is taken by Zoom");
    await expect(row(page, "Dictation").getByRole("img", { name: "Ctrl plus Alt plus D" })).toBeVisible();
  });

  test("Reset to defaults", async ({ page }) => {
    await open(page, {
      keybinds: [
        { action: "dictation", binding: "ctrl+shift+d" },
        { action: "agent", binding: "ctrl+alt+a" },
      ],
    });
    await goTo(page, "Keybinds");
    await page.getByRole("button", { name: "Reset to defaults" }).click();
    expect(await calls(page, "set_keybinds")).toEqual([]); // asks first (vf-53)
    await expect(page.getByRole("alert")).toContainText("1 custom keybind");
    await page.getByRole("button", { name: "Reset 1 keybind" }).click();
    expect(await calls(page, "set_keybinds")).toEqual([
      {
        binds: [
          { action: "dictation", binding: "ctrl+alt+d" },
          { action: "agent", binding: "ctrl+alt+a" },
        ],
      },
    ]);
  });
});

test.describe("models and work mode", () => {
  // Design pass 14 (CoS ruling): startup is app-wide, so it lives in Settings › General only, and
  // Models and work mode links there.
  test("Start Tellwright with Windows lives in General; Models and work mode links there", async ({ page }) => {
    await open(page);
    await goTo(page, "Models and work mode");
    await expect(page.getByRole("switch", { name: "Start Tellwright with Windows" })).toHaveCount(0);
    await page.getByRole("button", { name: "Startup options are in General" }).click();
    const sw = page.getByRole("switch", { name: "Start Tellwright with Windows" });
    // General's toggle is a native checkbox with the switch role: its state is checked, not aria-checked.
    await expect(sw).not.toBeChecked();
    // The input is visually hidden; a person clicks the track, its label.
    await sw.locator("xpath=..").click();
    await expect(sw).toBeChecked();
    expect(await calls(page, "change_autostart_setting")).toEqual([{ enabled: true }]);
  });

  test("shows both models and invents no numbers before the core reports them", async ({ page }) => {
    await open(page);
    await goTo(page, "Models and work mode");
    await expect(page.getByRole("heading", { name: "Speech to text" })).toBeVisible();
    await expect(page.getByRole("heading", { name: "Writing model" })).toBeVisible();
    await expect(page.getByText("GB")).toHaveCount(0);
    await expect(page.getByRole("switch", { name: "Work mode" })).toHaveCount(0);
  });
});

test("a rule count that can't load says so and retries", async ({ page }) => {
  await open(page, { failing: { get_rulesheet: "file is locked" } });
  await modeButton(page, "email").click();
  const card = page.getByRole("alert").filter({ hasText: "file is locked" });
  await expect(card).toBeVisible();
  await heal(page, "get_rulesheet");
  await card.getByRole("button", { name: "Try again" }).click();
  await expect(page.getByText("2 rules")).toBeVisible();
});

test.describe("notes folder", () => {
  const row = (page: Page) => page.getByRole("region", { name: "Notes folder" });

  test("shows the folder and opens it in File Explorer", async ({ page }) => {
    await open(page);
    await goTo(page, "Models and work mode");
    await expect(row(page)).toContainText("C:\\Users\\me\\Whisper");
    await row(page).getByRole("button", { name: "Open folder" }).click();
    expect(await calls(page, "docs_dir_open")).toEqual([{}]);
  });

  test("change the folder: picker, then docs_dir_set; only new notes move", async ({ page }) => {
    await open(page);
    await goTo(page, "Models and work mode");
    await row(page).getByRole("button", { name: "Change folder" }).click();
    // vf-47: a confirm that names what moves (rules) and what stays (existing notes).
    expect(await calls(page, "docs_dir_set")).toEqual([]);
    await expect(row(page)).toContainText("D:\\Notes");
    await expect(row(page)).toContainText("Rule files the new folder doesn't have are copied there");
    await expect(row(page)).toContainText("Notes and transcripts you already have stay in C:\\Users\\me\\Whisper");
    await row(page).getByRole("button", { name: "Use this folder" }).click();
    expect(await calls(page, "docs_dir_set")).toEqual([{ path: "D:\\Notes" }]);
    await expect(row(page)).toContainText("Copied 3 rule files to the new folder.");
  });

  test("cancelling the picker changes nothing", async ({ page }) => {
    await open(page, { pickFolder: null });
    await goTo(page, "Models and work mode");
    await row(page).getByRole("button", { name: "Change folder" }).click();
    await expect(row(page)).toContainText("C:\\Users\\me\\Whisper");
    expect(await calls(page, "docs_dir_set")).toEqual([]);
  });

  test("a cloud-synced folder gets a calm warning with the fix", async ({ page }) => {
    await open(page, { docsDir: { path: "C:\\Users\\me\\OneDrive\\Whisper", synced: true } });
    await goTo(page, "Models and work mode");
    await expect(row(page)).toContainText("syncs to the cloud");
    await expect(row(page)).toContainText("Pick a folder that doesn't sync");
  });

  test("a folder that can't be read says so and retries", async ({ page }) => {
    await open(page, { failing: { docs_dir_get: "disk not ready" } });
    await goTo(page, "Models and work mode");
    await expect(row(page)).toContainText("disk not ready");
    await heal(page, "docs_dir_get");
    await row(page).getByRole("button", { name: "Try again" }).click();
    await expect(row(page)).toContainText("C:\\Users\\me\\Whisper");
  });

  test("hidden until the core has the commands", async ({ page }) => {
    await open(page, { docsDir: "absent" });
    await goTo(page, "Models and work mode");
    await expect(page.getByRole("heading", { name: "Writing model" })).toBeVisible();
    await expect(row(page)).toHaveCount(0);
  });
});

test("empty modes", async ({ page }) => {
  await open(page, { modes: [] });
  await expect(page.getByText("No modes yet.")).toBeVisible();
});

test("a failed load shows the error and retries", async ({ page }) => {
  await open(page, { failing: { list_modes: "database is locked" } });
  await expect(page.getByRole("alert").filter({ hasText: "database is locked" })).toBeVisible();
  await heal(page, "list_modes");
  await page.getByRole("button", { name: "Try again" }).first().click();
  await expect(modeButton(page, "email")).toBeVisible();
});

test.describe("verification round 1", () => {
  const data = (page: Page, change: (d: MockData) => void) =>
    page.evaluate(`(${change.toString()})(window.__data)`);

  test("with the rule table not loaded, adding and removing are blocked (vf-40)", async ({ page }) => {
    await open(page, { failing: { get_mode_table: "database is locked" } });
    await goTo(page, "Apps to modes");
    await expect(page.getByRole("button", { name: "Add", exact: true })).toBeDisabled();
    expect(await calls(page, "set_mode_table")).toEqual([]);
  });

  test("adding merges onto the table as the core has it now (vf-40)", async ({ page }) => {
    await open(page);
    await goTo(page, "Apps to modes");
    await expect(page.getByRole("table", { name: "Apps and modes" })).toContainText("chrome.exe");
    await data(page, (d) => d.modeTable.push({ exe: "slack.exe", title_contains: "", mode: "chill message", priority: 0 }));
    await page.getByRole("textbox", { name: "App" }).fill("Code.exe");
    await page.getByRole("combobox", { name: "Mode" }).fill("AI prompt");
    await page.getByRole("button", { name: "Add", exact: true }).click();
    const saved = (await calls(page, "set_mode_table"))[0] as { rows: { exe: string }[] };
    expect(saved.rows.map((r) => r.exe)).toEqual(["chrome.exe", "discord.exe", "slack.exe", "Code.exe"]);
  });

  test("typing while the rulesheet saves is kept (vf-41)", async ({ page }) => {
    await open(page, { slowSave: true });
    await goTo(page, "Rulesheet");
    await page.getByRole("button", { name: "email" }).click();
    const sheet = page.getByRole("textbox", { name: "email rules" });
    await sheet.fill("- One.\n");
    await page.getByRole("button", { name: "Save rules" }).click();
    await sheet.press("End");
    await sheet.type("- Two.");
    await expect(page.getByText("Saved")).toBeVisible();
    await expect(sheet).toHaveValue("- One.\n- Two.");
    await expect(page.getByText("Unsaved changes")).toBeVisible();
  });

  test("unsaved rulesheet edits survive leaving the Dictation tab (vf-42)", async ({ page }) => {
    await open(page);
    await goTo(page, "Rulesheet");
    await page.getByRole("button", { name: "email" }).click();
    await page.getByRole("textbox", { name: "email rules" }).fill("draft kept");
    await goSection(page, "Meetings");
    await goSection(page, "Dictation");
    await goTo(page, "Rulesheet");
    await page.getByRole("button", { name: "email" }).click();
    await expect(page.getByRole("textbox", { name: "email rules" })).toHaveValue("draft kept");
  });

  test("a rulesheet the weekly update changed meanwhile shows a conflict, not a silent overwrite (vf-43)", async ({ page }) => {
    await open(page);
    await goTo(page, "Rulesheet");
    await page.getByRole("button", { name: "email" }).click();
    await data(page, (d) => (d.rulesheets.email = "- From the weekly update.\n"));
    await page.getByRole("textbox", { name: "email rules" }).fill("- Mine.\n");
    await page.getByRole("button", { name: "Save rules" }).click();
    await expect(page.getByRole("alert")).toContainText("The weekly update changed these rules");
    expect(await calls(page, "set_rulesheet")).toEqual([]);
    await page.getByRole("button", { name: "Keep mine" }).click();
    expect(await calls(page, "set_rulesheet")).toEqual([{ mode: "email", text: "- Mine.\n" }]);
  });

  test("a conflict can take the new rules instead (vf-43)", async ({ page }) => {
    await open(page);
    await goTo(page, "Rulesheet");
    await page.getByRole("button", { name: "email" }).click();
    await data(page, (d) => (d.rulesheets.email = "- From the weekly update.\n"));
    await page.getByRole("textbox", { name: "email rules" }).fill("- Mine.\n");
    await page.getByRole("button", { name: "Save rules" }).click();
    await page.getByRole("button", { name: "Use the new rules" }).click();
    await expect(page.getByRole("textbox", { name: "email rules" })).toHaveValue("- From the weekly update.\n");
    expect(await calls(page, "set_rulesheet")).toEqual([]);
  });

  test("reserved combos like Ctrl+V are refused (vf-44)", async ({ page }) => {
    await open(page);
    await goTo(page, "Keybinds");
    await page
      .getByRole("list", { name: "Keybinds" })
      .getByRole("listitem")
      .filter({ hasText: "Dictation" })
      .getByRole("button", { name: "Change" })
      .click();
    await page.keyboard.press("Control+KeyV");
    await expect(page.getByRole("alert")).toContainText("Ctrl + V is a Windows or editing shortcut");
    expect(await calls(page, "set_keybinds")).toEqual([]);
  });

  test("models_info from the core: a missing model says so with the fix (vf-45)", async ({ page }) => {
    await open(page, {
      workMode: true,
      modelsInfo: {
        speech_present: false,
        writer_present: true,
        speech_loaded: false,
        writer_loaded: true,
        ctx_size: 8192,
        need_bytes: 6386876416,
        used_bytes: null,
        budget_bytes: null,
      },
    });
    await goTo(page, "Models and work mode");
    const speech = page.getByRole("region", { name: "Speech to text" });
    await expect(speech).toContainText("Not downloaded");
    // No models_dir in this reply: the fix names the folder generically, never a hard-coded path (vf-45b).
    await expect(speech).toContainText("Its files aren't in Tellwright's models folder.");
    await expect(page.getByRole("region", { name: "Writing model" })).toContainText("8192");
    const wm = page.getByRole("switch", { name: "Work mode" });
    await wm.click();
    expect(await calls(page, "work_mode_set")).toEqual([{ on: false }]);
  });
});

test.describe("verification round 2", () => {
  const data = (page: Page, change: (d: MockData) => void) =>
    page.evaluate(`(${change.toString()})(window.__data)`);
  const folder = (page: Page) => page.getByRole("region", { name: "Notes folder" });

  test("cancelling the folder confirm changes nothing (vf-47)", async ({ page }) => {
    await open(page);
    await goTo(page, "Models and work mode");
    await folder(page).getByRole("button", { name: "Change folder" }).click();
    await folder(page).getByRole("button", { name: "Keep the current folder" }).click();
    await expect(folder(page)).toContainText("C:\\Users\\me\\Whisper");
    expect(await calls(page, "docs_dir_set")).toEqual([]);
  });

  test("a folder picker that fails says so instead of looking cancelled (vf-49)", async ({ page }) => {
    await open(page, { failing: { "plugin:dialog|open": "dialog unavailable" } });
    await goTo(page, "Models and work mode");
    await folder(page).getByRole("button", { name: "Change folder" }).click();
    await expect(folder(page).getByRole("alert")).toContainText("dialog unavailable");
  });

  test("a draft is checked against the rules it was written on, even after leaving the tab (vf-48)", async ({ page }) => {
    await open(page);
    await goTo(page, "Rulesheet");
    await page.getByRole("button", { name: "email" }).click();
    await page.getByRole("textbox", { name: "email rules" }).fill("- Mine.\n");
    await goSection(page, "Meetings");
    await data(page, (d) => (d.rulesheets.email = "- From the weekly update.\n"));
    await goSection(page, "Dictation");
    await goTo(page, "Rulesheet");
    await page.getByRole("button", { name: "email" }).click();
    await expect(page.getByRole("alert")).toContainText("The weekly update changed these rules");
    await expect(page.getByRole("textbox", { name: "email rules" })).toHaveValue("- Mine.\n");
    expect(await calls(page, "set_rulesheet")).toEqual([]);
  });

  test("the missing-model fix names the core's models folder (vf-45b)", async ({ page }) => {
    await open(page, {
      modelsInfo: {
        speech_present: false,
        writer_present: true,
        speech_loaded: false,
        writer_loaded: false,
        ctx_size: null,
        need_bytes: null,
        used_bytes: null,
        budget_bytes: null,
        models_dir: "E:\\AI\\models",
      },
    });
    await goTo(page, "Models and work mode");
    await expect(page.getByRole("region", { name: "Speech to text" })).toContainText("E:\\AI\\models");
    await expect(page.getByText("%USERPROFILE%")).toHaveCount(0);
  });
});

test.describe("verification round 3", () => {
  const data = (page: Page, change: (d: MockData) => void) =>
    page.evaluate(`(${change.toString()})(window.__data)`);
  const folder = (page: Page) => page.getByRole("region", { name: "Notes folder" });
  const changeTo = async (page: Page) => {
    await goTo(page, "Models and work mode");
    await folder(page).getByRole("button", { name: "Change folder" }).click();
    await folder(page).getByRole("button", { name: "Use this folder" }).click();
  };

  test("the report names what was copied and what was kept (vf-55, vf-56)", async ({ page }) => {
    await open(page, { copyReport: { copied: ["rulesheet/email.md"], kept: ["rulesheet/basic.md", "rulesheet/notes.md"] } });
    await changeTo(page);
    await expect(folder(page)).toContainText("Copied 1 rule file to the new folder.");
    await expect(folder(page)).toContainText("Kept 2 rule files the new folder already had; Tellwright uses those now.");
  });

  test("nothing copied and nothing kept says so plainly (vf-56)", async ({ page }) => {
    await open(page, { copyReport: { copied: [], kept: [] } });
    await changeTo(page);
    await expect(folder(page)).toContainText("There were no rule files to bring over.");
  });

  test("a change the core refuses keeps the folder and says why (vf-55, vf-56)", async ({ page }) => {
    await open(page, { failing: { docs_dir_set: "email rules would arrive empty" } });
    await changeTo(page);
    await expect(folder(page).getByRole("alert")).toContainText("email rules would arrive empty");
    // The path row itself, not the confirm that also names the old folder (vf-60).
    await expect(folder(page).locator("strong.ds-mono")).toHaveText("C:\\Users\\me\\Whisper");
    await expect(folder(page).getByRole("alert")).toContainText("Tellwright still uses C:\\Users\\me\\Whisper");
  });

  test("Reset with no custom keybinds needs no confirm (vf-53)", async ({ page }) => {
    await open(page);
    await goTo(page, "Keybinds");
    await expect(page.getByRole("button", { name: "Reset to defaults" })).toBeDisabled();
  });

  test("the remove confirm follows its rule when rows move (vf-54)", async ({ page }) => {
    await open(page);
    await goTo(page, "Apps to modes");
    await page.getByRole("button", { name: "Remove the discord.exe rule" }).click();
    // Another rule lands above it before the user confirms.
    await data(page, (d) => d.modeTable.push({ exe: "aaa.exe", title_contains: "", mode: "notes", priority: 9 }));
    await page.getByRole("textbox", { name: "App" }).fill("Code.exe");
    await page.getByRole("combobox", { name: "Mode" }).fill("AI prompt");
    await page.getByRole("button", { name: "Add", exact: true }).click();
    await page.getByRole("button", { name: "Confirm remove the discord.exe rule" }).click();
    const last = (await calls(page, "set_mode_table")).at(-1) as { rows: { exe: string }[] };
    expect(last.rows.map((r) => r.exe)).toEqual(["aaa.exe", "chrome.exe", "Code.exe"]);
  });

  test("Revert during a conflict takes the rules as they are now (vf-57)", async ({ page }) => {
    await open(page);
    await goTo(page, "Rulesheet");
    await page.getByRole("button", { name: "email" }).click();
    await data(page, (d) => (d.rulesheets.email = "- From the weekly update.\n"));
    await page.getByRole("textbox", { name: "email rules" }).fill("- Mine.\n");
    await page.getByRole("button", { name: "Save rules" }).click();
    await page.getByRole("button", { name: "Revert" }).click();
    await page.getByRole("button", { name: "Discard my edits" }).click();
    await expect(page.getByRole("textbox", { name: "email rules" })).toHaveValue("- From the weekly update.\n");
  });

  test("a restored draft can't be saved until its rules load (vf-57)", async ({ page }) => {
    await open(page);
    await goTo(page, "Rulesheet");
    await page.getByRole("button", { name: "email" }).click();
    await page.getByRole("textbox", { name: "email rules" }).fill("- Draft.\n");
    await goSection(page, "Meetings");
    await page.evaluate(() => ((window as unknown as { __fail: Record<string, string> }).__fail.get_rulesheet = "file is locked"));
    await goSection(page, "Dictation");
    await goTo(page, "Rulesheet");
    await page.getByRole("button", { name: "email" }).click();
    await expect(page.getByText("Unsaved changes")).toBeVisible();
    await expect(page.getByRole("button", { name: "Save rules" })).toBeDisabled();
  });
});

// t6 Task 16 SM-UI: the text models by role (models_info's dictation_model and meeting_model,
// the models wiring), through the mocked IPC.
test.describe("t6 Task 16: the two text models", () => {
  const data = (page: Page, change: (d: MockData) => void) =>
    page.evaluate(`(${change.toString()})(window.__data)`);
  const row = (status: Record<string, unknown>) => ({
    model: "gemma-4-e4b-it-Q4_K_M.gguf",
    present: true,
    ctx_size: 8192,
    need_bytes: 6442450944,
    shared: false,
    status,
  });

  test("Loading turns to Loaded without a reload, and a failure shows its reason", async ({ page }) => {
    await open(page, {
      workMode: true,
      modelsInfo: {
        speech_present: true,
        writer_present: true,
        speech_loaded: true,
        writer_loaded: false,
        ctx_size: 8192,
        need_bytes: 6442450944,
        used_bytes: null,
        budget_bytes: null,
        dictation_model: row({ state: "Loading" }),
        meeting_model: row({ state: "Failed", reason: "Not enough free memory for the notes model." }),
      },
    });
    await goTo(page, "Models and work mode");
    const dictation = page.getByRole("region", { name: "Dictation model" });
    const notes = page.getByRole("region", { name: "Meeting notes model" });
    await expect(page.getByRole("region", { name: "Writing model" })).toHaveCount(0);
    await expect(dictation.locator(".w-status")).toHaveText("Loading");
    await expect(dictation).toContainText("Needs 6.0 GB loaded, with a 8192-token context.");
    await expect(notes).toContainText("Couldn't load");
    await expect(notes).toContainText("Not enough free memory for the notes model.");
    // The core finishes loading: the page's quiet re-read (every 2 s) picks it up.
    await data(page, (d) => {
      (d.modelsInfo!.dictation_model as { status: unknown }).status = { state: "Ready" };
    });
    // The status dot itself: the row's about text also says "Loaded in work mode".
    await expect(dictation.locator(".w-status")).toHaveText("Loaded", { timeout: 5000 });
    await expect(dictation).not.toContainText("Loading");
  });
});
