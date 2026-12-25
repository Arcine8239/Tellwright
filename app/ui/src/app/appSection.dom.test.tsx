// @vitest-environment happy-dom
// The main window's section, as App keeps it: the sidebar, a page's link to another section, and the
// tray's asks (t6 tray-followups). t6-vf-207: a tray ask that arrives while first run or the returning
// permissions screen is up does nothing, so setup still ends on the usual first page; an ask that
// arrives while the window is still loading (a cold start the tray opened) is kept until the app shows.
// t6-vf-208: a sidebar click drops the tray's Dictation page, so Dictation later opens on its first page.
import { act, StrictMode, useEffect } from "react";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

const h = vi.hoisted(() => ({
  fire: null as ((e: { payload: { section: string } }) => void) | null,
  kept: null as string | null,
  takes: 0,
  jobs: [] as (string | null | undefined)[],
}));

vi.mock("@/bindings", () => ({
  commands: {
    takeMainSection: () => {
      h.takes += 1;
      const data = h.kept;
      h.kept = null;
      return Promise.resolve({ status: "ok", data });
    },
  },
  events: {
    mainSection: {
      listen: (cb: (e: { payload: { section: string } }) => void) => {
        h.fire = cb;
        return Promise.resolve(() => {});
      },
    },
  },
}));

vi.mock("@/agent/state", () => ({
  requestChat: () => {},
  requestJob: (job: string | null | undefined) => {
    if (job) h.jobs.push(job);
  },
}));

import { useAppSection, type AppStage } from "./appSection";
import { openSection } from "./sectionNav";
import { PageBoundary } from "@/components/ErrorBoundary";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let shown: ReturnType<typeof useAppSection>;

const Probe = ({ stage }: { stage: AppStage }) => {
  shown = useAppSection(stage);
  return null;
};

const render = async (stage: AppStage, strict = false) => {
  await act(async () => root.render(strict ? <StrictMode><Probe stage={stage} /></StrictMode> : <Probe stage={stage} />));
};
const fire = (section: string) => act(async () => h.fire?.({ payload: { section } }));

beforeEach(() => {
  h.fire = null;
  h.kept = null;
  h.takes = 0;
  h.jobs = [];
  const el = document.createElement("div");
  document.body.append(el);
  root = createRoot(el);
});
afterEach(() => {
  act(() => root.unmount());
  document.body.innerHTML = "";
});

test("t6-vf-207: a tray ask during first run does nothing; setup ends on the usual first page", async () => {
  await render("loading");
  await render("onboarding");
  await fire("dictation/models");
  await fire("agent/job/job-7");
  expect(shown.currentSection).toBe("dictation");
  expect(shown.dictationOpen).toBeUndefined();
  expect(h.jobs).toEqual([]);
  // First run finishes: the app opens on Dictation, not on the page asked for during setup.
  await render("app");
  expect(shown.currentSection).toBe("dictation");
  expect(shown.dictationOpen).toBeUndefined();
  expect(h.jobs).toEqual([]);
});

test("t6-vf-207: a cold start's ask is kept while the window loads and opens when the app shows", async () => {
  h.kept = "dictation/models";
  await render("loading");
  expect(shown.currentSection).toBe("dictation");
  expect(shown.dictationOpen).toBeUndefined();
  await render("app");
  expect(shown.currentSection).toBe("dictation");
  expect(shown.dictationOpen).toEqual({ page: "models", n: 1 });
});

test("t6-vf-207: a cold start's ask is dropped when the window turns out to need first run", async () => {
  h.kept = "agent/job/job-9";
  await render("loading");
  await render("onboarding");
  await render("app");
  expect(shown.currentSection).toBe("dictation");
  expect(h.jobs).toEqual([]);
});

test("once the app is up, a tray ask opens its page and a job's notice its job", async () => {
  await render("app");
  await fire("dictation/keybinds");
  expect(shown.currentSection).toBe("dictation");
  expect(shown.dictationOpen).toEqual({ page: "keybinds", n: 1 });
  await fire("agent/job/job-3");
  expect(shown.currentSection).toBe("agent");
  expect(shown.dictationOpen).toBeUndefined();
  expect(h.jobs).toEqual(["job-3"]);
});

test("t6-vf-208: a sidebar click drops the tray's Dictation page", async () => {
  await render("app");
  await fire("dictation/models");
  expect(shown.dictationOpen).toEqual({ page: "models", n: 1 });
  act(() => shown.chooseSection("general"));
  expect(shown.currentSection).toBe("general");
  expect(shown.dictationOpen).toBeUndefined();
  // Back to Dictation by the sidebar: its first page, not the tray's old ask.
  act(() => shown.chooseSection("dictation"));
  expect(shown.currentSection).toBe("dictation");
  expect(shown.dictationOpen).toBeUndefined();
});

test("t6-vf-208: a page's link to another section drops it the same way", async () => {
  await render("app");
  await fire("dictation/models");
  act(() => openSection("dictation"));
  expect(shown.currentSection).toBe("dictation");
  expect(shown.dictationOpen).toBeUndefined();
});

// vb-clapp-L1 (b): App draws the page in a PageBoundary, which gets pageKey as its ask. A crashed page
// used to stay crashed when the tray asked for the section already shown. A healthy one is left alone:
// remounting it dropped the job a notice's click had just opened, and the page's own state.
let crash = false;
let mounts = 0;
const Page = () => {
  useEffect(() => {
    mounts += 1;
  }, []);
  if (crash) throw new Error("page crashed");
  // eslint-disable-next-line i18next/no-literal-string
  return <p data-page>page</p>;
};
const Shell = ({ stage }: { stage: AppStage }) => {
  shown = useAppSection(stage);
  return (
    <PageBoundary section={shown.currentSection} ask={shown.pageKey}>
      <Page />
    </PageBoundary>
  );
};
const page = () => document.querySelector("[data-page]")?.textContent ?? "";

test("vb-clapp-L1: a crashed page renders again on a tray ask or a sidebar click for the same section", async () => {
  vi.spyOn(console, "error").mockImplementation(() => {});
  // React's dev build reports a caught render error to window too; the boundary handles it.
  const swallow = (e: Event) => e.preventDefault();
  window.addEventListener("error", swallow);
  crash = true;
  await act(async () => root.render(<Shell stage="app" />));
  expect(page()).toBe("");
  crash = false;
  await fire("dictation/models");
  expect(shown.currentSection).toBe("dictation");
  expect(page()).toBe("page");

  crash = true;
  await fire("dashboard");
  expect(page()).toBe("");
  crash = false;
  act(() => shown.chooseSection("dashboard"));
  expect(page()).toBe("page");

  crash = true;
  act(() => shown.showSection("agent"));
  expect(page()).toBe("");
  crash = false;
  act(() => shown.showSection("agent"));
  expect(page()).toBe("page");
  window.removeEventListener("error", swallow);
  vi.mocked(console.error).mockRestore();
});

test("vb-clapp-L1: App's page boundary gets the section and, as its ask, pageKey", () => {
  const app = readFileSync(join(__dirname, "..", "App.tsx"), "utf8");
  expect(app).toMatch(/<PageBoundary\s+section=\{currentSection\}\s+ask=\{pageKey\}/);
});

test("a healthy page isn't remounted when it's asked for again; another section starts fresh", async () => {
  crash = false;
  mounts = 0;
  await act(async () => root.render(<Shell stage="app" />));
  expect(mounts).toBe(1);
  await fire("dictation/models");
  act(() => shown.chooseSection("dictation"));
  act(() => shown.showSection("dictation"));
  expect(page()).toBe("page");
  expect(mounts).toBe(1);
  act(() => shown.showSection("agent"));
  expect(mounts).toBe(2);
});

test("t6-vf-208: in StrictMode a cold start's page opens once and a sidebar click still drops it", async () => {
  h.kept = "dictation/models";
  await render("loading", true);
  await render("app", true);
  expect(h.takes).toBe(1);
  expect(shown.currentSection).toBe("dictation");
  expect(shown.dictationOpen).toEqual({ page: "models", n: 1 });
  act(() => shown.chooseSection("dictation"));
  expect(shown.dictationOpen).toBeUndefined();
});
