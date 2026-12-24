// @vitest-environment happy-dom
// The keys a screen names are the ones the core registers (get_keybinds). The old settings field
// (bindings.transcribe, "ctrl+space") is registered by nothing: a fresh install that was told to press
// it got no dictation.
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative } from "node:path";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const h = vi.hoisted(() => ({ binds: [] as { action: string; binding: string }[], fails: false }));
vi.mock("@/ipc", () => ({
  ipc: {
    settings: {
      getKeybinds: async () => (h.fails ? { status: "error", error: "no database" } : { status: "ok", data: h.binds }),
      setKeybinds: async (next: typeof h.binds) => ((h.binds = next), { status: "ok", data: null }),
    },
  },
}));

import { useAgentKey } from "@/agent/agentKey";
import { saveKeybinds, useKeybinds } from "./useKeybinds";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

function Probe() {
  const keys = useKeybinds();
  const agent = useAgentKey();
  return <p>{`${keys.dictation ?? "none"} | ${agent ?? "none"}`}</p>;
}

let root: Root;
let el: HTMLDivElement;
beforeEach(() => {
  h.binds = [
    { action: "dictation", binding: "ctrl+alt+d" },
    { action: "agent", binding: "ctrl+alt+a" },
  ];
  h.fails = false;
  el = document.body.appendChild(document.createElement("div"));
  root = createRoot(el);
});
afterEach(() => {
  act(() => root.unmount());
  el.remove();
});
const show = () => act(async () => root.render(<Probe />));

describe("the user's keybinds", () => {
  it("are the registered ones, and every screen follows a save", async () => {
    await show();
    expect(el.textContent).toBe("Ctrl+Alt+D | Ctrl+Alt+A");
    await act(async () => {
      await saveKeybinds([
        { action: "dictation", binding: "ctrl+alt+g" },
        { action: "agent", binding: "ctrl+shift+a" },
      ]);
    });
    expect(el.textContent).toBe("Ctrl+Alt+G | Ctrl+Shift+A");
  });

  it("are unknown until the core says them: never a default", async () => {
    h.fails = true;
    await show();
    expect(el.textContent).toBe("none | none");
  });
});

const SRC = join(__dirname, "..");
const sources = (dir: string): string[] =>
  readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return sources(path);
    return /\.tsx?$/.test(name) && !/\.test\.tsx?$/.test(name) && name !== "bindings.ts" ? [path] : [];
  });
/** Files whose code (comment lines left out) matches. */
const naming = (what: RegExp) =>
  sources(SRC)
    .filter((path) =>
      readFileSync(path, "utf8")
        .split("\n")
        .some((line) => !/^\s*(\/\/|\/\*|\*|\{\/\*)/.test(line) && what.test(line)),
    )
    .map((path) => relative(SRC, path).replace(/\\/g, "/"));

describe("no screen reads a key from anywhere else", () => {
  it("nothing reads the old settings field", () => {
    expect(naming(/current_binding|bindings\??\.transcribe|getSetting\(\s*["']bindings["']/)).toEqual([]);
  });

  it("no screen writes a default key in: only the editor's Reset knows them", () => {
    expect(naming(/["'`]ctrl\+alt\+[da]["'`]/i)).toEqual(["app/dictation/Keybinds.tsx"]);
  });

  it("keys are saved through the one function that tells the other screens", () => {
    expect(naming(/\bsetKeybinds\(/)).toEqual(["hooks/useKeybinds.ts"]);
  });
});

describe("captures and mocks show the core's default keys", () => {
  const E2E = join(SRC, "..", "e2e");
  const core = readFileSync(join(SRC, "..", "..", "core", "src", "ipc", "settings.rs"), "utf8");
  const at = core.indexOf("pub const DEFAULT_KEYBINDS");
  const defaults = Object.fromEntries([...core.slice(at, core.indexOf("];", at)).matchAll(/\("(\w+)", "([^"]+)"\)/g)].map((m) => [m[1], m[2]]));
  const files = sources(E2E).filter((path) => /Capture|support/.test(relative(E2E, path)));

  it("every mocked keybind is the core's default for its action", () => {
    expect(defaults.dictation).toBe("ctrl+alt+d");
    const wrong = files.flatMap((path) =>
      [...readFileSync(path, "utf8").matchAll(/action: "(\w+)", binding: "([^"]+)"|"ctrl\+space"/g)]
        .filter(([, action, binding]) => !action || defaults[action] !== binding)
        .map(([found]) => `${relative(E2E, path)}: ${found}`),
    );
    expect(wrong).toEqual([]);
  });
});
