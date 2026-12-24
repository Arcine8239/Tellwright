// @vitest-environment happy-dom
// t6-24: the Agent page's state follows the real work state. A work-mode change makes it read the
// agent's state again, so it never keeps a stale "Work mode is off" after work mode turned on.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

type Handler = (e: { payload: unknown }) => void;
const h = vi.hoisted(() => {
  const listeners = new Map<string, Handler[]>();
  const add = (name: string, fn: Handler) => {
    listeners.set(name, [...(listeners.get(name) ?? []), fn]);
    return () => listeners.set(name, (listeners.get(name) ?? []).filter((f) => f !== fn));
  };
  const fire = (name: string, payload: unknown) => (listeners.get(name) ?? []).forEach((f) => f({ payload }));
  return { listeners, add, fire, state: { state: "off", badge: 0, detail: null } as Record<string, unknown> };
});

vi.mock("@tauri-apps/api/event", () => ({ listen: async (name: string, fn: Handler) => h.add(name, fn) }));
vi.mock("@/bindings", () => ({
  commands: { agentState: async () => ({ status: "ok", data: { ...h.state } }) },
  events: { agent: { listen: async (fn: Handler) => h.add("agent", fn) } },
}));

import { registerJobOpener, requestJob, takeParkedJob, useAgentState } from "./state";

function Show() {
  const [s] = useAgentState();
  return <p data-testid="s">{s ? s.state : "loading"}</p>;
}

let root: Root;
let el: HTMLDivElement;
const shown = () => el.querySelector('[data-testid="s"]')?.textContent;
const settle = () => act(async () => new Promise((r) => setTimeout(r, 0)));

beforeEach(() => {
  h.listeners.clear();
  h.state = { state: "off", badge: 0, detail: null };
  el = document.createElement("div");
  document.body.append(el);
  root = createRoot(el);
});

afterEach(() => {
  act(() => root.unmount());
  el.remove();
});

test("a work-mode change reads the agent's state again", async () => {
  await act(async () => root.render(<Show />));
  await settle();
  expect(shown()).toBe("off");
  // Work mode turned on and the agent started; its own State event was missed.
  h.state = { state: "idle", badge: 0, detail: null };
  await act(async () => h.fire("work-mode", { state: "On", cause: "Manual", error: null }));
  await settle();
  expect(shown()).toBe("idle");
});

test("the agent's own State event still wins at once", async () => {
  await act(async () => root.render(<Show />));
  await settle();
  await act(async () => h.fire("agent", { type: "State", state: "busy", badge: 0, detail: null }));
  expect(shown()).toBe("busy");
});

// t6-31: a job asked for (a notice, the open-panel event) opens on a mounted Agent page, or waits
// for the page to mount, never both, and never twice.
test("a job asked for before the Agent page mounts waits for it, once", () => {
  takeParkedJob();
  requestJob("job-1");
  expect(takeParkedJob()).toBe("job-1");
  expect(takeParkedJob()).toBeNull();
});

test("a job asked for while the Agent page is mounted opens there and isn't parked", () => {
  takeParkedJob();
  const opened: string[] = [];
  const off = registerJobOpener((job) => opened.push(job));
  requestJob("job-2");
  expect(opened).toEqual(["job-2"]);
  expect(takeParkedJob()).toBeNull();
  off();
  requestJob("job-3");
  expect(opened).toEqual(["job-2"]);
  expect(takeParkedJob()).toBe("job-3");
});
