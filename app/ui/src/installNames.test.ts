// The product is Tellwright; the app's data and models folders kept the old name. Where the uninstaller
// looks for them is checked beside its hook (app/ai/scripts/tests/UninstallHook.Tests.ps1).
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const app = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const read = (path: string) => readFileSync(join(app, path), "utf8");

describe("the installed name", () => {
  it("is Tellwright, with the identifier it had", () => {
    const conf: { productName: string; identifier: string } = JSON.parse(read("core/tauri.conf.json"));
    expect([conf.productName, conf.identifier]).toEqual(["Tellwright", "local.whisper.app"]);
  });

  it("is not the data folder's or the models folder's", () => {
    expect(read("core/src/store/mod.rs")).toContain('_ => local_app_data.join("Whisper")');
    expect(read("ai/src/models.rs")).toContain('_ => home.join("Whisper-models")');
  });
});

// A window's title is shown text (the taskbar, Alt+Tab, screen readers), so it says the shown name.
describe("the window titles", () => {
  it("say Tellwright, never the old name", () => {
    const windows: { title?: string }[] = JSON.parse(read("core/tauri.conf.json")).app.windows;
    expect(windows.map((w) => w.title).filter((t) => !t?.startsWith("Tellwright"))).toEqual([]);
  });
});
