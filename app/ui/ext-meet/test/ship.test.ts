// d281: the installer carries the built extension, so an installed user can load it without building anything.
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const app = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
const read = (p: string) => readFileSync(join(app, p), "utf8");

describe("the extension ships with the app", () => {
  it("the Tauri build builds it before bundling", () => {
    const conf = JSON.parse(read("core/tauri.conf.json"));
    expect(conf.build.beforeBuildCommand).toContain("npm --prefix ui run build:ext");
    // It lands under resources/, which the bundle carries whole.
    expect(conf.bundle.resources).toContain("resources/**/*");
  });

  it("its build writes the folder Settings points at", () => {
    expect(read("ui/ext-meet/build.mjs")).toMatch(/core["', )]+["']resources["', )]+["']meet-extension/);
    // Settings asks the core, which copies that folder to a fixed one and answers with it.
    expect(read("ui/src/app/meetings/MeetingSettings.tsx")).toContain("meet_extension_dir");
  });

  it("the built copy is not committed", () => {
    expect(read("core/.gitignore")).toContain("resources/meet-extension/");
  });
});
