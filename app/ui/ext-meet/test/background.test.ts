// vb-13: the service worker's wiring, with post.ts's real send (only fetch and the extension APIs are fakes).
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ReaderEvent } from "../src/events";

type Listener = (...args: never[]) => void;

function fakeChrome(stored: Record<string, unknown>) {
  const on = () => {
    const fns: Listener[] = [];
    return { fns, addListener: (fn: Listener) => void fns.push(fn) };
  };
  return {
    runtime: { sendMessage: vi.fn(), onMessage: on(), onInstalled: on(), openOptionsPage: vi.fn(async () => {}) },
    storage: { local: { get: vi.fn(async () => stored), set: vi.fn() }, onChanged: on() },
    action: {
      setBadgeText: vi.fn(async () => {}),
      setBadgeBackgroundColor: vi.fn(async () => {}),
      setTitle: vi.fn(async () => {}),
      onClicked: on(),
    },
  };
}

const event: ReaderEvent = { t_ms: 1, platform: "meet", kind: { type: "Speaking", name: "Priya" } };
let chrome: ReturnType<typeof fakeChrome>;
let fetched: { url: string; init: RequestInit }[];

async function start(stored: Record<string, unknown>, status = 204) {
  chrome = fakeChrome(stored);
  fetched = [];
  vi.stubGlobal("chrome", chrome);
  vi.stubGlobal("fetch", async (url: string, init: RequestInit) => (fetched.push({ url, init }), new Response(null, { status })));
  vi.resetModules();
  await import("../src/background");
}
const fire = (l: { fns: Listener[] }, ...args: unknown[]) => l.fns.forEach((f) => (f as (...a: unknown[]) => void)(...args));
const badge = () => chrome.action.setBadgeText.mock.calls.map((c) => (c as unknown as [{ text: string }])[0].text);
const titles = () => chrome.action.setTitle.mock.calls.map((c) => (c as unknown as [{ title: string }])[0].title);

beforeEach(() => vi.restoreAllMocks());
afterEach(() => vi.unstubAllGlobals());

describe("background (the service worker)", () => {
  it("posts a reader event with its browser tab to Tellwright and clears the badge", async () => {
    await start({ pairing: { port: 47821, token: "tok" } });
    fire(chrome.runtime.onMessage, { kind: "reader-event", event }, { tab: { id: 7 } });
    await vi.waitFor(() => expect(badge()).toEqual([""]));
    expect(fetched).toHaveLength(1);
    expect(fetched[0].url).toBe("http://127.0.0.1:47821/events");
    expect(JSON.parse(String(fetched[0].init.body))).toEqual({ ...event, tab: 7 });
  });

  it("with empty storage posts nothing and shows the red '!' for pairing", async () => {
    await start({});
    fire(chrome.runtime.onMessage, { kind: "reader-event", event }, { tab: { id: 7 } });
    await vi.waitFor(() => expect(badge()).toEqual(["!"]));
    expect(fetched).toEqual([]);
    expect(titles()[0]).toContain("not paired");
  });

  it("a refused token shows the red '!' to paste the code again", async () => {
    await start({ pairing: { port: 47821, token: "old" } }, 401);
    fire(chrome.runtime.onMessage, { kind: "reader-event", event }, { tab: { id: 7 } });
    await vi.waitFor(() => expect(titles()).toHaveLength(1));
    expect(badge()).toEqual(["!"]);
    expect(titles()[0]).toContain("refused");
  });

  it("shows the pairing page's Save and test result, and ignores other messages", async () => {
    await start({});
    fire(chrome.runtime.onMessage, { kind: "pair-result", result: "refused" }, {});
    fire(chrome.runtime.onMessage, { kind: "pair-result", result: "nonsense" }, {});
    fire(chrome.runtime.onMessage, { kind: "something-else" }, {});
    fire(chrome.runtime.onMessage, { kind: "reader-event", event: { t_ms: "1" } }, {});
    await new Promise((r) => setTimeout(r, 10));
    expect(badge()).toEqual(["!"]);
    expect(titles()[0]).toContain("refused");
    expect(fetched).toEqual([]);
  });

  it("first install without a pairing opens the pairing page; with one it does not", async () => {
    await start({});
    fire(chrome.runtime.onInstalled);
    await vi.waitFor(() => expect(chrome.runtime.openOptionsPage).toHaveBeenCalledTimes(1));
    expect(badge()).toEqual(["!"]);
    await start({ pairing: { port: 47821, token: "tok" } });
    fire(chrome.runtime.onInstalled);
    await new Promise((r) => setTimeout(r, 10));
    expect(chrome.runtime.openOptionsPage).not.toHaveBeenCalled();
  });

  it("a cleared pairing shows at once; the toolbar icon opens the pairing page", async () => {
    await start({});
    fire(chrome.storage.onChanged, { pairing: {} }, "local");
    fire(chrome.storage.onChanged, { other: {} }, "local");
    await vi.waitFor(() => expect(badge()).toEqual(["!"]));
    fire(chrome.action.onClicked);
    expect(chrome.runtime.openOptionsPage).toHaveBeenCalledTimes(1);
  });
});
