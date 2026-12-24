// @vitest-environment happy-dom
// The spin and flourish are for a finish with nothing failed, refused or stopped; any other finish,
// and a read that fails, is a small nod.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, test, vi } from "vitest";
import { moodOf } from "@/agent/mood";
import type { AgentState } from "@/agent/state";
import { useCheer } from "./life";

const h = vi.hoisted(() => ({ read: async (): Promise<unknown> => null }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: () => h.read() }));
vi.mock("@tauri-apps/api/event", () => ({ emit: async () => {}, listen: async () => () => {} }));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const at = (state: string) => ({ state, badge: 0, detail: null }) as AgentState;
const read = (clean_end: boolean) => async () => ({ running: [], recent: [], waiting: 0, clean_end });
const fails = async () => {
  throw new Error("ipc down");
};

function Watch({ agent, cheer, nod }: { agent: AgentState; cheer: () => void; nod: () => void }) {
  useCheer(agent, cheer, nod);
  return null;
}

test.each([
  ["a clean finish", read(true), 1, 0],
  ["a finish with a refusal, failure or stop", read(false), 0, 1],
  ["a read that fails", fails, 0, 1],
])("%s", async (_what, answer, spins, nods) => {
  h.read = answer;
  const cheer = vi.fn();
  const nod = vi.fn();
  const el = document.createElement("div");
  const root = createRoot(el);
  await act(async () => root.render(<Watch agent={at("busy")} cheer={cheer} nod={nod} />));
  await act(async () => root.render(<Watch agent={at("idle")} cheer={cheer} nod={nod} />));
  await act(async () => new Promise((r) => setTimeout(r, 0)));
  expect(cheer).toHaveBeenCalledTimes(spins);
  expect(nod).toHaveBeenCalledTimes(nods);
  act(() => root.unmount());
});

test("a nod is its own mood, and the spin wins over it", () => {
  expect(moodOf(at("idle"), { nodding: true })).toBe("nod");
  expect(moodOf(at("idle"), { cheering: true, nodding: true })).toBe("happy");
  expect(moodOf(at("error"), { nodding: true })).toBe("oops");
});
