// @vitest-environment happy-dom
// DF-KEYS (B9): Dictation › Keybinds. The core's keybind commands are faked here; nothing real
// registers a key. A capture starts with Change and takes the next keydown on the window.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

type Bind = { action: string; binding: string };

const h = vi.hoisted(() => ({
  binds: [] as Bind[],
  calls: [] as [string, unknown][],
  /** The calls the page made while it mounted (`show` clears `calls` after). */
  mountCalls: [] as [string, unknown][],
  /** While set, set_keybinds waits for it (the page is saving). */
  gate: null as Promise<void> | null,
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: async (cmd: string, args: Record<string, unknown> = {}) => {
    h.calls.push([cmd, args]);
    switch (cmd) {
      case "get_keybinds":
        return h.binds.map((b) => ({ ...b }));
      case "set_keybinds":
        if (h.gate) await h.gate;
        h.binds = (args.binds as Bind[]).map((b) => ({ ...b }));
        return null;
      case "suspend_all_bindings":
      case "resume_all_bindings":
        return null;
    }
    throw `command ${cmd} not found`;
  },
}));

import { Keybinds } from "./Keybinds";

const K = en.dictationSettings.keybinds;

let host: HTMLDivElement;
let root: Root | null = null;
beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({
    resources: { en: { translation: en } },
    lng: "en",
    interpolation: { escapeValue: false },
  });
});
beforeEach(() => {
  h.binds = [
    { action: "dictation", binding: "ctrl+alt+d" },
    { action: "agent", binding: "ctrl+alt+a" },
    { action: "meeting", binding: "ctrl+alt+shift+m" },
    { action: "flag", binding: "ctrl+alt+f" },
  ];
  h.calls = [];
  h.gate = null;
  host = document.createElement("div");
  document.body.appendChild(host);
});
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  host.remove();
});

const flush = async () => {
  for (let i = 0; i < 5; i++) await act(async () => {});
};
async function show() {
  root = createRoot(host);
  await act(async () => root!.render(<Keybinds />));
  await flush();
  h.mountCalls = h.calls;
  h.calls = [];
}
const rowOf = (action: string) =>
  [...host.querySelectorAll("li")].find(
    (li) => li.querySelector("strong")?.textContent === (K.actions as Record<string, string>)[action],
  )!;
const buttonOf = (action: string) => rowOf(action).querySelector("button")!;
const called = (cmd: string) => h.calls.filter(([c]) => c === cmd);
const alerts = () => [...host.querySelectorAll('[role="alert"]')].map((a) => a.textContent ?? "");

async function change(action: string) {
  const b = buttonOf(action);
  b.focus();
  await act(async () => b.click());
  await flush();
}
async function press(init: KeyboardEventInit) {
  await act(async () => {
    window.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init }));
  });
  await flush();
}

// VB batch 5 (t6-vf-46): a key the core's parser doesn't know is refused on the page, in plain
// words naming the keys, instead of being sent to the core.
test("a key Tellwright can't register is refused before saving, naming the keys", async () => {
  await show();
  await change("dictation");
  await press({ code: "Minus", key: "-", ctrlKey: true, altKey: true });
  expect(called("set_keybinds")).toEqual([]);
  expect(alerts().join(" ")).toContain("Ctrl + Alt + Minus");
  expect(h.binds[0].binding).toBe("ctrl+alt+d");
});

// VB batch 5: while the page captures a new combo, Whisper's own keybinds are paused in the core
// (suspend_all_bindings), so pressing one of them reaches the page instead of starting dictation;
// they come back (resume_all_bindings) however the capture ends.
test("a capture pauses Tellwright's own keybinds and a saved combo brings them back", async () => {
  await show();
  await change("dictation");
  expect(called("suspend_all_bindings")).toHaveLength(1);
  expect(called("resume_all_bindings")).toHaveLength(0);
  // The agent's own combo reaches the page: it is refused as taken, not run.
  await press({ code: "KeyA", key: "a", ctrlKey: true, altKey: true });
  expect(alerts().join(" ")).toContain("Agent already uses Ctrl + Alt + A");
  expect(called("resume_all_bindings")).toHaveLength(1);
  await change("dictation");
  await press({ code: "KeyG", key: "g", ctrlKey: true, altKey: true });
  expect(h.binds[0].binding).toBe("ctrl+alt+g");
  expect(called("suspend_all_bindings")).toHaveLength(2);
  expect(called("resume_all_bindings")).toHaveLength(2);
});

test("Esc, Cancel, leaving the button and leaving the page each bring the keybinds back", async () => {
  await show();
  await change("agent");
  await press({ code: "Escape", key: "Escape" });
  expect(called("resume_all_bindings")).toHaveLength(1);
  await change("agent");
  await change("agent"); // Cancel
  expect(called("resume_all_bindings")).toHaveLength(2);
  await change("flag");
  await act(async () => buttonOf("flag").blur());
  await flush();
  expect(called("resume_all_bindings")).toHaveLength(3);
  await change("meeting");
  act(() => root?.unmount());
  root = null;
  await flush();
  expect(called("resume_all_bindings")).toHaveLength(4);
  expect(called("suspend_all_bindings")).toHaveLength(4);
});

// vc-hunt-M26 (Keybinds part): saving a combo used to disable the focused Change button, so focus
// dropped to the page. It stays focusable while saving (aria-disabled, a click does nothing) and
// keeps the focus.
test("the Change button keeps focus while a combo saves, and is only aria-disabled", async () => {
  await show();
  let open!: () => void;
  h.gate = new Promise<void>((r) => (open = r));
  await change("dictation");
  await press({ code: "KeyG", key: "g", ctrlKey: true, altKey: true });
  const b = buttonOf("dictation");
  expect(b.hasAttribute("disabled")).toBe(false);
  expect(b.getAttribute("aria-disabled")).toBe("true");
  expect(buttonOf("agent").getAttribute("aria-disabled")).toBe("true");
  expect(document.activeElement).toBe(b);
  // A click while saving starts no capture.
  await act(async () => buttonOf("agent").click());
  await flush();
  expect(called("suspend_all_bindings")).toHaveLength(1);
  await act(async () => open());
  await flush();
  expect(h.binds[0].binding).toBe("ctrl+alt+g");
  expect(buttonOf("dictation").getAttribute("aria-disabled")).toBeNull();
  expect(document.activeElement).toBe(buttonOf("dictation"));
});

// vc-hunt-M26: Reset's confirm opens with Keep mine focused, and when it closes (either answer)
// focus goes back to Reset instead of the page.
test("Reset's confirm takes focus and gives it back to Reset", async () => {
  h.binds[0].binding = "ctrl+alt+g";
  await show();
  const reset = [...host.querySelectorAll("button")].find((x) => x.textContent === K.reset)!;
  reset.focus();
  await act(async () => reset.click());
  await flush();
  expect(document.activeElement?.textContent).toBe(K.keepMine);
  await act(async () => (document.activeElement as HTMLButtonElement).click());
  await flush();
  expect(document.activeElement).toBe(reset);
  // vb-dfkeys-L1: Esc in the confirm closes it, resets nothing, and gives focus back to Reset.
  await act(async () => reset.click());
  await flush();
  expect(document.activeElement?.textContent).toBe(K.keepMine);
  await act(async () => {
    document.activeElement!.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", code: "Escape", bubbles: true, cancelable: true }),
    );
  });
  await flush();
  expect(alerts()).toEqual([]);
  expect(h.binds[0].binding).toBe("ctrl+alt+g");
  expect(document.activeElement).toBe(reset);
  await act(async () => reset.click());
  await flush();
  const confirm = [...host.querySelectorAll("button")].find((x) => x.textContent === "Reset 1 keybind")!;
  confirm.focus();
  await act(async () => confirm.click());
  await flush();
  expect(h.binds[0].binding).toBe("ctrl+alt+d");
  expect(document.activeElement).toBe(reset);
});

// vc-hunt-L30 (Keybinds part): each Change button says which keybind it changes, and while it
// captures, which change it cancels.
test("each Change button names its keybind", async () => {
  await show();
  expect(buttonOf("dictation").getAttribute("aria-label")).toBe("Change the dictation keybind");
  expect(buttonOf("agent").getAttribute("aria-label")).toBe("Change the agent keybind");
  expect(buttonOf("meeting").getAttribute("aria-label")).toBe("Change the meeting notes keybind");
  expect(buttonOf("flag").getAttribute("aria-label")).toBe("Change the flag keybind");
  await change("meeting");
  expect(buttonOf("meeting").getAttribute("aria-label")).toBe("Cancel changing the meeting notes keybind");
});

// vc-hunt-L29 (Keybinds part): the capture prompt is said by one live region that is always on the
// page, so it is announced; a region inserted together with its text often isn't.
test("the capture prompt goes into a live region that was already there", async () => {
  await show();
  const live = host.querySelectorAll('[role="status"]');
  expect(live).toHaveLength(1);
  expect(live[0].textContent).toBe("");
  await change("dictation");
  const now = host.querySelectorAll('[role="status"]');
  expect(now).toHaveLength(1);
  expect(now[0]).toBe(live[0]);
  expect(now[0].textContent).toContain("Esc to keep Ctrl+Alt+D");
  await press({ code: "Escape", key: "Escape" });
  expect(live[0].textContent).toBe("");
});

// The Operator's reload fix (A): a page that reloaded mid-capture never ran its cleanup, so the
// page resumes Whisper's own keybinds once when it mounts. With nothing paused the core does nothing.
test("the page resumes Tellwright's own keybinds once when it mounts", async () => {
  await show();
  expect(h.mountCalls.filter(([c]) => c === "resume_all_bindings")).toHaveLength(1);
  expect(h.mountCalls.filter(([c]) => c === "suspend_all_bindings")).toHaveLength(0);
});

// The Operator's reload fix, condition 6: the core ends a pause by itself after 60 s, so a capture
// left open re-pauses every 20 s; the refresh stops with the capture.
test("a capture left open re-pauses every 20 seconds, and stops when it ends", async () => {
  await show();
  vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
  try {
    await change("dictation");
    expect(called("suspend_all_bindings")).toHaveLength(1);
    await act(async () => {
      vi.advanceTimersByTime(20_000);
    });
    expect(called("suspend_all_bindings")).toHaveLength(2);
    await act(async () => {
      vi.advanceTimersByTime(40_000);
    });
    expect(called("suspend_all_bindings")).toHaveLength(4);
    await press({ code: "Escape", key: "Escape" });
    await act(async () => {
      vi.advanceTimersByTime(60_000);
    });
    expect(called("suspend_all_bindings")).toHaveLength(4);
    expect(called("resume_all_bindings")).toHaveLength(1);
  } finally {
    vi.useRealTimers();
  }
});
