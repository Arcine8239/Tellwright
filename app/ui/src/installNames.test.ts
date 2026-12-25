// The installer, its folder and the uninstaller (nsis/hooks.nsh) follow `productName`; the app's data and
// models folders are literals in Rust. Change one without the others and the uninstaller looks in the
// wrong place, and the old app's uninstaller can delete the renamed app's data. They move together, with a
// checked copy of the user's data.
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const app = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const read = (path: string) => readFileSync(join(app, path), "utf8");

const name: string = JSON.parse(read("core/tauri.conf.json")).productName;

describe("the installed name", () => {
  it("is the data folder's name", () => {
    expect(read("core/src/store/mod.rs")).toContain(`_ => local_app_data.join("${name}")`);
  });

  it("is the models folder's name", () => {
    expect(read("ai/src/models.rs")).toContain(`_ => home.join("${name}-models")`);
  });

  it("is what the uninstaller looks under, never a literal", () => {
    const hooks = read("core/nsis/hooks.nsh");
    expect(hooks).toContain('StrCpy $HkDataDir "$LOCALAPPDATA\\${PRODUCTNAME}"');
    expect(hooks).toContain('StrCpy $HkModelsDir "$PROFILE\\${PRODUCTNAME}-models"');
    expect(hooks).not.toMatch(/\$(LOCALAPPDATA|PROFILE)\\[A-Za-z]/);
  });
});

// A window's title is shown text (the taskbar, Alt+Tab, screen readers), so it says the shown name.
describe("the window titles", () => {
  it("say Tellwright, never the old name", () => {
    const windows: { title?: string }[] = JSON.parse(read("core/tauri.conf.json")).app.windows;
    expect(windows.map((w) => w.title).filter((t) => !t?.startsWith("Tellwright"))).toEqual([]);
  });
});
