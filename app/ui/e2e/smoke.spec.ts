import { expect, test } from "@playwright/test";
import { goSection } from "./support/menu";

// The four feature tabs and their menu labels.
const ROUTES = [
  ["dictation", "Dictation"],
  ["meetings", "Meetings"],
  ["agent", "Agent"],
  ["dashboard", "Dashboard"],
] as const;

// Runs against the Vite dev server with Tauri's IPC mocked: every command answers an empty list
// (the shell iterates model and notice lists) except the settings read it needs at startup.
test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => {
    const w = window as unknown as Record<string, unknown>;
    let nextId = 1;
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
      invoke: async (cmd: string) => {
        if (cmd === "get_app_settings") {
          return {
            onboarding_completed: true,
            selected_model: "",
            bindings: {},
            debug_mode: false,
            post_process_enabled: false,
          };
        }
        if (cmd === "plugin:event|listen") return nextId++;
        return [];
      },
    };
  });
});

test("app_shell_renders", async ({ page }) => {
  await page.goto("/");
  for (const [id, label] of ROUTES) {
    await goSection(page, label);
    await expect(page.getByTestId(`route-${id}`)).toBeVisible();
  }
});
