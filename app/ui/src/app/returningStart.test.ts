// d161 (orchestrator, Windows only): a returning Windows user with a denied microphone gets no window
// at start; the overlay explains a blocked mic when they dictate. macOS keeps its check, because that
// is where lost accessibility access is noticed.
import { beforeEach, expect, test, vi } from "vitest";

const h = vi.hoisted(() => ({
  os: "windows",
  accessibility: true,
  microphone: true,
  windowsMic: { supported: true, overall_access: "denied" } as Record<string, unknown>,
  calls: [] as string[],
}));

vi.mock("@tauri-apps/plugin-os", () => ({ platform: () => h.os }));
vi.mock("tauri-plugin-macos-permissions-api", () => ({
  checkAccessibilityPermission: async () => h.accessibility,
  checkMicrophonePermission: async () => h.microphone,
}));
vi.mock("@/bindings", () => ({
  commands: {
    showMainWindowCommand: async () => {
      h.calls.push("show");
      return { status: "ok", data: null };
    },
    getWindowsMicrophonePermissionStatus: async () => {
      h.calls.push("windowsMic");
      return h.windowsMic;
    },
  },
}));

import { returningStart } from "./returningStart";

beforeEach(() => {
  h.os = "windows";
  h.accessibility = true;
  h.microphone = true;
  h.windowsMic = { supported: true, overall_access: "denied" };
  h.calls = [];
});

test("a returning Windows user with a denied microphone gets no window and lands in the app", async () => {
  expect(await returningStart()).toBe("done");
  expect(h.calls).not.toContain("show");
  // Nothing at start reads the microphone on Windows any more.
  expect(h.calls).toEqual([]);
});

test("on macOS, lost accessibility access still brings the window forward on the permissions page", async () => {
  h.os = "macos";
  h.accessibility = false;
  expect(await returningStart()).toBe("permissions");
  expect(h.calls).toEqual(["show"]);
});

test("on macOS, a denied microphone still brings the permissions page", async () => {
  h.os = "macos";
  h.microphone = false;
  expect(await returningStart()).toBe("permissions");
  expect(h.calls).toEqual(["show"]);
});

test("on macOS with both permissions, the app opens and no window is forced", async () => {
  h.os = "macos";
  expect(await returningStart()).toBe("done");
  expect(h.calls).toEqual([]);
});
