// @vitest-environment happy-dom
// (the Line asks the window about reduced motion, so these static renders need one)
// The dashboard view's states, rendered without a DOM: loading, error, first run, an empty tab,
// blocks through the Component Library's <Block/> on the grid, frame controls and a refused edit.
import { beforeAll, describe, expect, it, vi } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "../../i18n/locales/en/translation.json";
import type { BlockRow } from "@/bindings";
import type { DashboardState } from "./store";
import { DashboardView, HudView, blockActions, type DashboardHandlers } from "./view";

vi.mock("@/blocks/blocks.css", () => ({}));
vi.mock("./dashboard.css", () => ({}));

beforeAll(async () => {
  await i18n.use(initReactI18next).init({ lng: "en", resources: { en: { translation: en } }, interpolation: { escapeValue: false } });
});

const handlers: DashboardHandlers = {
  select: vi.fn(),
  retry: vi.fn(),
  edit: vi.fn(),
  setPinned: vi.fn(),
  remove: vi.fn(),
  dismiss: vi.fn(),
  refresh: vi.fn(),
  retryJob: vi.fn(),
  openAgent: vi.fn(),
  failed: vi.fn(),
  actions: { sendJob: vi.fn(), openUrl: vi.fn(), copyText: vi.fn(), revealFile: vi.fn() },
};
const TABS = [
  { id: 1, name: "Notes", position: 0 },
  { id: 2, name: "Actions", position: 1 },
];
const row = (id: number, block_type: string, fields: unknown, extra: Partial<BlockRow> = {}): BlockRow =>
  ({ id, tab: 1, block_type, fields, pinned: false, origin: "agent", user_edited: false, ...extra }) as BlockRow;
const view = (s: Partial<DashboardState>) =>
  renderToStaticMarkup(<DashboardView state={{ phase: "ready", tabs: TABS, tab: 1, blocks: [], ...s }} h={handlers} now={0} />);

describe("DashboardView", () => {
  it("loading shows placeholder cards, busy", () => {
    const html = view({ phase: "loading", tabs: [], tab: null });
    expect(html).toContain('aria-busy="true"');
    expect(html).toContain("dash-skeleton");
  });

  it("an error says what failed and offers a retry", () => {
    const html = view({ phase: "error", error: "storage: database is locked", tabs: [], tab: null });
    expect(html).toContain('role="alert"');
    expect(html).toContain("Couldn&#x27;t load the dashboard");
    expect(html).toContain("restart Tellwright from the tray");
    // D-2 (design pass): the core's own words are kept for support, behind a closed "Show details".
    expect(html).toMatch(/<details class="dash-detail"><summary>Show details<\/summary>[\s\S]*storage: database is locked/);
    expect(html).not.toMatch(/<details[^>]* open/);
    expect(html).toContain("Try again");
  });

  // D-3: the error carries a mark, as the empty state does.
  it("an error is marked like the empty state", () => {
    expect(view({ phase: "error", error: "x", tabs: [], tab: null })).toContain("dash-message__icon");
  });

  // D-1: every state has the page's h1, as Meetings and Your words do.
  it("every state has the Dashboard heading", () => {
    for (const s of [
      { phase: "error" as const, error: "x", tabs: [], tab: null },
      { phase: "loading" as const, tabs: [], tab: null },
      { tabs: [], tab: null },
      { blocks: [] },
    ]) {
      expect(view(s)).toMatch(/<h1[^>]*>Dashboard<\/h1>/);
    }
  });

  it("the first run explains what will appear and how", () => {
    const html = view({ tabs: [], tab: null });
    expect(html).toContain("Your dashboard is empty");
    expect(html).toContain("Ask the agent");
    expect(html).toContain("Try asking: “Start a four minute tea timer.”");
    expect(html).not.toContain('role="tablist"');
  });

  // Overhaul "One line": an empty state is a flat line with one bump, never a sparkle.
  it("the empty states draw the line", () => {
    for (const s of [{ tabs: [] }, { tabs: TABS, activeTab: TABS[0].id, blocks: [] }]) {
      const html = view(s as Partial<DashboardState>);
      expect(html).toContain('data-state="empty"');
      expect(html).not.toContain("lucide-sparkles");
      // Look review 1, item 10: from the left, across the page, not a centred paragraph.
      expect(html).toContain('class="dash-empty"');
    }
  });

  it("an empty tab names the tab", () => {
    const html = view({ blocks: [] });
    expect(html).toContain('role="tablist"');
    expect(html).toContain("Nothing on Notes yet");
  });

  it("tabs: the open one is selected and the only one in the tab order", () => {
    const html = view({});
    expect(html).toMatch(/<button[^>]*role="tab"[^>]*aria-selected="true"[^>]*tabindex="0"[^>]*>Notes/);
    expect(html).toMatch(/<button[^>]*role="tab"[^>]*aria-selected="false"[^>]*tabindex="-1"[^>]*>Actions/);
  });

  it("blocks render through <Block/>, each sized on the grid, with pin and remove", () => {
    const html = view({
      blocks: [
        row(10, "notes_table", { columns: ["Note"], rows: [["Dentist Tuesday 3pm"]] }),
        row(11, "timer", { label: "Tea", seconds: 300 }, { pinned: true }),
        row(12, "kanban", { columns: [{ name: "To do", cards: [{ title: "Report" }] }] }),
      ],
    });
    expect(html).toContain('data-block="notes_table"');
    expect(html).toContain("Dentist Tuesday 3pm");
    expect(html).toMatch(/dash-cell dash-span-m[^"]*" data-block-id="10"/);
    expect(html).toMatch(/dash-cell dash-span-s[^"]*" data-block-id="11"/);
    expect(html).toMatch(/dash-cell dash-span-wide[^"]*" data-block-id="12"/);
    expect(html).toMatch(/aria-pressed="true"[^>]*aria-label="Unpin Tea"|aria-label="Unpin Tea"[^>]*aria-pressed="true"/);
    expect(html).toContain('aria-label="Remove Notes table"');
  });

  it("an unknown block type shows the unsupported note, not a crash", () => {
    const html = view({ blocks: [row(13, "iframe", { src: "https://x.example" })] });
    expect(html).toContain('data-state="unsupported"');
  });

  // Complib round 2: a failed block offers Retry, wired by the host (retry by job id, else refresh this block).
  it("a block whose fetch failed offers Retry", () => {
    const html = view({ blocks: [row(14, "text", { body: "x", status: { state: "error", message: "The page didn't load", job_id: "j17" } })] });
    expect(html).toContain("The page didn&#x27;t load");
    expect(html).toContain("Ask Tellwright to retry");
  });

  it("a refused edit shows its reason next to the block", () => {
    const html = view({ blocks: [row(10, "text", { body: "x" })], notice: { block: 10, kind: "save", error: "needs_approval" } });
    expect(html).toMatch(/data-block-id="10"[\s\S]*role="alert"[\s\S]*put back[\s\S]*Details: needs_approval/);
    expect(html).toContain("Dismiss");
  });

  it("a failed action says what failed and the fix, without raw text", () => {
    const html = view({ blocks: [row(10, "text", { body: "x" })], notice: { block: 10, kind: "send" } });
    expect(html).toContain("Couldn&#x27;t send that to the agent. Check work mode is on, then try again.");
    expect(html).not.toContain("Details:");
  });

  it("switching tabs shows placeholder cards in the panel, never a blank panel", () => {
    const html = view({ phase: "loading", blocks: [] });
    expect(html).toContain('role="tablist"');
    expect(html).toMatch(/role="tabpanel"[^>]*aria-busy="true"[\s\S]*dash-skeleton/);
  });

  it("a tab that failed to load says so inside its panel, with Try again; the tabs stay", () => {
    const html = view({ tab: 2, tabError: "storage: busy" });
    expect(html).toContain('role="tablist"');
    expect(html).toContain("Couldn&#x27;t load Actions");
    expect(html).toContain("Your other tabs still work");
    expect(html).toMatch(/<details class="dash-detail"><summary>Show details<\/summary>[\s\S]*storage: busy/);
    expect(html).toContain("Try again");
  });
});

describe("blockActions", () => {
  it("reports a failed action against its block and passes the outcome on", async () => {
    const failed = vi.fn();
    const h = { ...handlers, failed, actions: { ...handlers.actions, sendJob: vi.fn(async () => false), copyText: vi.fn(async () => true) } };
    const a = blockActions(h, 7);
    expect(await a.sendJob("x")).toBe(false);
    expect(failed).toHaveBeenCalledWith(7, "send");
    expect(await a.copyText("y")).toBe(true);
    expect(failed).toHaveBeenCalledTimes(1);
  });
  it("a host that doesn't report (the gallery) is left alone", () => {
    const a = blockActions({ ...handlers, actions: { ...handlers.actions, openUrl: vi.fn(() => undefined) } }, 7);
    expect(a.openUrl("https://example.com")).toBeUndefined();
  });
});

describe("HudView", () => {
  it("shows each pinned block compactly, with unpin", () => {
    const html = renderToStaticMarkup(
      <HudView blocks={[row(11, "timer", { label: "Tea", seconds: 300 }, { pinned: true })]} h={handlers} now={0} />,
    );
    expect(html).toContain("wb--hud");
    expect(html).toContain('aria-label="Unpin Tea"');
  });
  it("nothing pinned renders nothing", () => {
    expect(renderToStaticMarkup(<HudView blocks={[]} h={handlers} now={0} />)).toBe("");
  });
  it("a failed load shows a compact error with Try again, not an empty window", () => {
    const html = renderToStaticMarkup(<HudView blocks={[]} h={handlers} now={0} problem="hud" onRetry={() => {}} />);
    // Danger is never colour alone: the line has its mark too.
    expect(html).toContain("lucide-circle-alert");
    expect(html).toContain('role="alert"');
    expect(html).toContain("Couldn&#x27;t load your pinned blocks. Try again.");
    expect(html).toContain("Try again</button>");
  });
});
