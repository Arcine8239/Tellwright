import { expect, test, vi } from "vitest";

// vb-clapp-L2 (e): the help link is the banner's own; nothing else uses it, so it isn't exported.
vi.mock("@/bindings", () => ({ commands: {} }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: async () => {} }));

test("SecureInputWarning exports only the banner", async () => {
  const mod = await import("./SecureInputWarning");
  expect(Object.keys(mod)).toEqual(["default"]);
});
