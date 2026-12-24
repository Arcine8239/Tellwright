// @vitest-environment happy-dom
// t6 tray-followups (Dict Backend 42c41b2, CoS ruling): a tray item asks the main window for a page.
// A cold start finds the ask with takeMainSection(); a running window hears the main-section event.
// "dictation/models" opens Dictation › Models (where work mode is), and any other key is ignored.
import { act, StrictMode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

const h = vi.hoisted(() => ({
  fire: null as ((e: { payload: { section: string } }) => void) | null,
  take: null as null | (() => Promise<unknown>),
  unlistened: 0,
}));

vi.mock("@/bindings", () => ({
  commands: {
    takeMainSection: () => (h.take ? h.take() : Promise.resolve({ status: "ok", data: null })),
  },
  events: {
    mainSection: {
      listen: (cb: (e: { payload: { section: string } }) => void) => {
        h.fire = cb;
        return Promise.resolve(() => {
          h.unlistened += 1;
        });
      },
    },
  },
}));

import { parseMainSection, useMainSection, type MainTarget } from "./mainSection";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let opened: MainTarget[];

const Probe = () => {
  useMainSection((t) => opened.push(t));
  return null;
};

const mount = async () => {
  const el = document.createElement("div");
  document.body.append(el);
  root = createRoot(el);
  await act(async () => root.render(<Probe />));
};

beforeEach(() => {
  h.fire = null;
  h.take = null;
  h.unlistened = 0;
  opened = [];
});
afterEach(() => {
  act(() => root?.unmount());
  document.body.innerHTML = "";
});

test("the tray keys map to their pages; anything else is ignored", () => {
  expect(parseMainSection("dashboard")).toEqual({ section: "dashboard" });
  expect(parseMainSection("general")).toEqual({ section: "general" });
  expect(parseMainSection("dictation/models")).toEqual({ section: "dictation", page: "models" });
  expect(parseMainSection("dictation/keybinds")).toEqual({ section: "dictation", page: "keybinds" });
  for (const raw of ["", "models", "dictation", "dictation/nope", "toString", "__proto__", null, undefined]) {
    expect(parseMainSection(raw)).toBeNull();
  }
});

// vc-t6-24-M1: the core sends "agent" for the tray's two agent items and the agent keybind
// (agent::PAGE); the main window must land on the Agent page, not just show itself.
test("the tray's agent items and the agent keybind open the Agent page", async () => {
  expect(parseMainSection("agent")).toEqual({ section: "agent" });
  h.take = () => Promise.resolve({ status: "ok", data: "agent" });
  await mount();
  expect(opened).toEqual([{ section: "agent" }]);
  await act(async () => h.fire?.({ payload: { section: "agent" } }));
  expect(opened).toEqual([{ section: "agent" }, { section: "agent" }]);
});

// t6-31: a job's notice (finished or needs your OK) opens that job's page, on cold start too.
test("a job's notice key opens the Agent page on that job; a bad id opens nothing", async () => {
  expect(parseMainSection("agent/job/job-42")).toEqual({ section: "agent", job: "job-42" });
  for (const raw of ["agent/job/", "agent/job", "agent/jobs/x", "agent/job/a/b"]) expect(parseMainSection(raw)).toBeNull();
  h.take = () => Promise.resolve({ status: "ok", data: "agent/job/job-42" });
  await mount();
  expect(opened).toEqual([{ section: "agent", job: "job-42" }]);
});

test("a cold start opens the page the tray asked for", async () => {
  h.take = () => Promise.resolve({ status: "ok", data: "dictation/models" });
  await mount();
  expect(opened).toEqual([{ section: "dictation", page: "models" }]);
});

test("nothing asked, a failed take, or an unknown key opens nothing", async () => {
  for (const r of [
    { status: "ok", data: null },
    { status: "error", error: "no window" },
    { status: "ok", data: "somewhere/else" },
  ]) {
    h.take = () => Promise.resolve(r);
    await mount();
    act(() => root.unmount());
  }
  h.take = () => Promise.reject(new Error("ipc down"));
  await mount();
  expect(opened).toEqual([]);
});

test("a running window follows each main-section event, ignoring unknown keys", async () => {
  await mount();
  await act(async () => h.fire?.({ payload: { section: "general" } }));
  await act(async () => h.fire?.({ payload: { section: "bogus" } }));
  await act(async () => h.fire?.({ payload: { section: "dictation/models" } }));
  expect(opened).toEqual([{ section: "general" }, { section: "dictation", page: "models" }]);
});

test("an event that lands before the startup take wins over the older ask", async () => {
  // Only the startup read answers here (the event's own read, which clears the kept copy, stays out).
  let resolve: ((v: unknown) => void) | undefined;
  h.take = () => new Promise((r) => (resolve ??= r));
  await mount();
  await act(async () => h.fire?.({ payload: { section: "dictation/models" } }));
  await act(async () => resolve?.({ status: "ok", data: "dashboard" }));
  expect(opened).toEqual([{ section: "dictation", page: "models" }]);
});

// t6-vf-207 (extended): an event this UI doesn't know opens nothing, so it must not cancel the
// startup take's valid page either.
test("an unknown-key event before the startup take doesn't cancel its page", async () => {
  let resolve: ((v: unknown) => void) | undefined;
  h.take = () => new Promise((r) => (resolve ??= r));
  await mount();
  await act(async () => h.fire?.({ payload: { section: "somewhere/else" } }));
  await act(async () => resolve?.({ status: "ok", data: "dictation/models" }));
  expect(opened).toEqual([{ section: "dictation", page: "models" }]);
});

test("a running window that follows an event also takes the kept page, so a later start doesn't jump to it", async () => {
  let kept: string | null = null;
  let takes = 0;
  h.take = () => {
    takes += 1;
    const data = kept;
    kept = null;
    return Promise.resolve({ status: "ok", data });
  };
  await mount();
  expect(takes).toBe(1);
  // The core keeps the page for a cold start and also sends the event to the running window.
  kept = "dictation/models";
  await act(async () => h.fire?.({ payload: { section: "dictation/models" } }));
  expect(takes).toBe(2);
  expect(kept).toBeNull();
  expect(opened).toEqual([{ section: "dictation", page: "models" }]);
  // The main window mounts again later (it was closed and reopened): nothing is left to jump to.
  act(() => root.unmount());
  opened = [];
  await mount();
  expect(opened).toEqual([]);
});

test("unmounting stops listening", async () => {
  await mount();
  await act(async () => root.unmount());
  expect(h.unlistened).toBe(1);
});

// t6-vf-206: takeMainSection consumes the ask. StrictMode (dev builds) runs the effect twice, so the
// first run's take used to win the key and then drop it as unmounted, and the page never opened.
test("in StrictMode a cold start's page still opens, once", async () => {
  let kept: string | null = "dictation/models";
  let takes = 0;
  h.take = () => {
    takes += 1;
    const data = kept;
    kept = null;
    return Promise.resolve({ status: "ok", data });
  };
  const el = document.createElement("div");
  document.body.append(el);
  root = createRoot(el);
  await act(async () =>
    root.render(
      <StrictMode>
        <Probe />
      </StrictMode>,
    ),
  );
  expect(opened).toEqual([{ section: "dictation", page: "models" }]);
  expect(takes).toBe(1);
});

test("a later mount asks again instead of reopening the start page", async () => {
  let kept: string | null = "agent";
  h.take = () => {
    const data = kept;
    kept = null;
    return Promise.resolve({ status: "ok", data });
  };
  await mount();
  expect(opened).toEqual([{ section: "agent" }]);
  act(() => root.unmount());
  kept = "dashboard";
  await mount();
  expect(opened).toEqual([{ section: "agent" }, { section: "dashboard" }]);
});
