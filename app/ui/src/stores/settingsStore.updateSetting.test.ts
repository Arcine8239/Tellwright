// vc-hunt-L13: updateSetting shows the new value at once and puts the old one back if the core
// refuses. The bindings don't throw on a refusal; they resolve { status: "error" }, so a refused
// change used to stay shown as if it had been saved.
import { beforeEach, expect, test, vi } from "vitest";

const h = vi.hoisted(() => ({
  answer: null as null | (() => Promise<unknown>),
  calls: [] as unknown[],
}));

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@/bindings", () => ({
  commands: {
    changeDebugModeSetting: (value: boolean) => {
      h.calls.push(value);
      return h.answer ? h.answer() : Promise.resolve({ status: "ok", data: null });
    },
  },
}));

import type { AppSettings } from "@/bindings";
import { useSettingsStore } from "./settingsStore";

beforeEach(() => {
  h.answer = null;
  h.calls = [];
  useSettingsStore.setState({
    settings: { debug_mode: false, audio_feedback: true } as unknown as AppSettings,
    isUpdating: {},
  });
  vi.spyOn(console, "error").mockImplementation(() => {});
});

const debugMode = () => useSettingsStore.getState().settings?.debug_mode;

test("a saved change stays", async () => {
  await useSettingsStore.getState().updateSetting("debug_mode", true);
  expect(h.calls).toEqual([true]);
  expect(debugMode()).toBe(true);
});

test("a change the core refuses with { status: 'error' } is undone", async () => {
  h.answer = () => Promise.resolve({ status: "error", error: "refused" });
  await useSettingsStore.getState().updateSetting("debug_mode", true);
  expect(h.calls).toEqual([true]);
  expect(debugMode()).toBe(false);
  expect(useSettingsStore.getState().isUpdatingKey("debug_mode")).toBe(false);
});

test("a change whose call throws is undone", async () => {
  h.answer = () => Promise.reject(new Error("ipc down"));
  await useSettingsStore.getState().updateSetting("debug_mode", true);
  expect(debugMode()).toBe(false);
});

test("undoing a refused change leaves the other settings as they are now", async () => {
  let refuse: ((v: unknown) => void) | undefined;
  h.answer = () => new Promise((r) => (refuse = r));
  const pending = useSettingsStore.getState().updateSetting("debug_mode", true);
  // Another setting changes while this one waits for the core.
  useSettingsStore.setState((s) => ({ settings: { ...s.settings!, audio_feedback: false } }));
  refuse?.({ status: "error", error: "refused" });
  await pending;
  expect(debugMode()).toBe(false);
  expect(useSettingsStore.getState().settings?.audio_feedback).toBe(false);
});
