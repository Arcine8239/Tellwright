// @vitest-environment happy-dom
// chat-5: the composer. Enter sends and Shift+Enter adds a line (never while an input method is
// composing), Send becomes Stop while a job of this chat runs, the limit is the message alone, and a
// reason that stops it is said in words with a way forward.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "../../i18n/locales/en/translation.json";
import { Composer, type ComposerProps } from "./Composer";

beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({
    resources: { en: { translation: en } },
    lng: "en",
    interpolation: { escapeValue: false },
    react: { useSuspense: false },
  });
});

let root: Root;
let el: HTMLDivElement;
beforeEach(() => {
  el = document.createElement("div");
  document.body.append(el);
  root = createRoot(el);
});
afterEach(() => {
  act(() => root.unmount());
  el.remove();
});

const fns = () => ({ onChange: vi.fn(), onSend: vi.fn(), onStop: vi.fn(), onEscape: vi.fn(), onOpenSettings: vi.fn(), onTurnOnWork: vi.fn() });
type F = ReturnType<typeof fns>;
const show = (f: F, props: Partial<ComposerProps> = {}) =>
  act(() => root.render(<Composer value="Compare the three laptops" running={false} limit={16000} {...f} {...props} />));
const box = () => el.querySelector("textarea") as HTMLTextAreaElement;
const btn = (name: RegExp) => [...el.querySelectorAll("button")].find((b) => name.test(b.textContent || b.getAttribute("aria-label") || "")) as HTMLButtonElement | undefined;
const press = (k: string, init: KeyboardEventInit = {}) => {
  const e = new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true, ...init });
  act(() => void box().dispatchEvent(e));
  return e;
};

describe("sending", () => {
  it("is a named field with its hint, and Enter sends", () => {
    const f = fns();
    show(f);
    expect(box().getAttribute("aria-label")).toBe("Message the agent");
    expect(el.textContent).toContain("Enter sends · Shift+Enter adds a line");
    const e = press("Enter");
    expect(f.onSend).toHaveBeenCalledTimes(1);
    expect(e.defaultPrevented).toBe(true);
  });

  it("Shift+Enter adds a line and sends nothing", () => {
    const f = fns();
    show(f);
    const e = press("Enter", { shiftKey: true });
    expect(f.onSend).not.toHaveBeenCalled();
    expect(e.defaultPrevented).toBe(false);
  });

  it("Enter while an input method is composing is the method's, not a send", () => {
    const f = fns();
    show(f);
    press("Enter", { isComposing: true });
    expect(f.onSend).not.toHaveBeenCalled();
  });

  it("an empty or blank message cannot be sent, by key or by button", () => {
    const f = fns();
    show(f, { value: "   \n " });
    press("Enter");
    expect(btn(/^Send$/)!.disabled).toBe(true);
    act(() => btn(/^Send$/)!.click());
    expect(f.onSend).not.toHaveBeenCalled();
  });

  it("the Send button sends", () => {
    const f = fns();
    show(f);
    act(() => btn(/^Send$/)!.click());
    expect(f.onSend).toHaveBeenCalledTimes(1);
  });

  it("typing tells the page the new text", () => {
    const f = fns();
    show(f);
    act(() => {
      const set = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
      set.call(box(), "Compare the three laptops in a table");
      box().dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(f.onChange).toHaveBeenCalledWith("Compare the three laptops in a table");
  });

  it("Esc leaves the field through the page", () => {
    const f = fns();
    show(f);
    press("Escape");
    expect(f.onEscape).toHaveBeenCalledTimes(1);
  });
});

describe("while a job of this chat runs", () => {
  it("Send is replaced by Stop, the field stays editable, and Enter does not send", () => {
    const f = fns();
    show(f, { running: true });
    expect(btn(/^Send$/)).toBeUndefined();
    expect(box().disabled).toBe(false);
    press("Enter");
    expect(f.onSend).not.toHaveBeenCalled();
    act(() => btn(/^Stop$/)!.click());
    expect(f.onStop).toHaveBeenCalledTimes(1);
  });
});

describe("the limit is the message alone", () => {
  it("says nothing until 2,000 characters are left, then says how many", () => {
    const f = fns();
    show(f, { value: "x".repeat(13999) });
    expect(el.textContent).not.toContain("characters left");
    show(f, { value: "x".repeat(14800) });
    expect(el.textContent).toContain("1,200 characters left");
    show(f, { value: "x".repeat(15999) });
    expect(el.textContent).toContain("1 character left");
  });

  it("counts code points of the trimmed text, as the core does (an emoji of one code point is one; trailing spaces are not counted)", () => {
    const f = fns();
    show(f, { value: "😀".repeat(14000), limit: 16000 });
    expect(el.textContent).toContain("2,000 characters left");
    show(f, { value: "x".repeat(15000) + "     ", limit: 16000 });
    expect(el.textContent).toContain("1,000 characters left");
  });

  it("over the limit it says by how much, Send is off, and the reason is attached to it", () => {
    const f = fns();
    show(f, { value: "x".repeat(16340) });
    const said = [...el.querySelectorAll("p")].find((n) => n.textContent?.includes("Too long by 340 characters."));
    expect(said).toBeTruthy();
    const send = btn(/^Send$/)!;
    expect(send.disabled).toBe(true);
    expect(send.getAttribute("aria-describedby")?.split(" ")).toContain(said!.id);
    press("Enter");
    expect(f.onSend).not.toHaveBeenCalled();
  });
});

describe("a screen reader is told at thresholds, not at every key", () => {
  const live = () => el.querySelector('[role="status"][data-count-status]')?.textContent;
  it("the visible number is not a live region; one status speaks, and only when a threshold is crossed", () => {
    const f = fns();
    show(f, { value: "x".repeat(14800) });
    const visible = [...el.querySelectorAll("p")].find((n) => n.textContent?.includes("1,200 characters left"))!;
    expect(visible.getAttribute("role")).toBeNull();
    expect(live()).toBe("Under 2,000 characters left.");
    show(f, { value: "x".repeat(14810) });
    expect(live()).toBe("Under 2,000 characters left.");
    show(f, { value: "x".repeat(15100) });
    expect(live()).toBe("Under 1,000 characters left.");
    show(f, { value: "x".repeat(15600) });
    expect(live()).toBe("Under 500 characters left.");
    show(f, { value: "x".repeat(15950) });
    expect(live()).toBe("Under 100 characters left.");
  });
  it("says nothing before 2,000 are left, and says Over the limit once past it", () => {
    const f = fns();
    show(f, { value: "x".repeat(10) });
    expect(live()).toBe("");
    show(f, { value: "x".repeat(16001) });
    expect(live()).toBe("Over the limit.");
    show(f, { value: "x".repeat(16040) });
    expect(live()).toBe("Over the limit.");
  });
});

describe("what stops it, in words", () => {
  it("no key: the field is off and it says what to do", () => {
    const f = fns();
    show(f, { blocked: "noKey" });
    expect(box().disabled).toBe(true);
    expect(el.textContent).toContain("Set WHISPER_ANTHROPIC_API_KEY, then restart Tellwright.");
  });

  it("no key, and no settings page to open: no button that leads nowhere", () => {
    const f = fns();
    show(f, { blocked: "noKey", onOpenSettings: undefined });
    expect(btn(/Open settings/)).toBeUndefined();
  });

  it("work mode off: says to turn it on, and Turn on does", () => {
    const f = fns();
    show(f, { blocked: "workOff" });
    expect(box().disabled).toBe(true);
    expect(el.textContent).toContain("Turn on work mode to chat.");
    act(() => btn(/^Turn on$/)!.click());
    expect(f.onTurnOnWork).toHaveBeenCalledTimes(1);
  });

  it("daily limit: the field stays, Send is off with the reason attached, and it can be raised in settings", () => {
    const f = fns();
    show(f, { blocked: "dailyCap" });
    expect(box().disabled).toBe(false);
    const alert = el.querySelector('[role="alert"]')!;
    expect(alert.textContent).toContain("The daily limit is reached.");
    const send = btn(/^Send$/)!;
    expect(send.disabled).toBe(true);
    expect(send.getAttribute("aria-describedby")?.split(" ")).toContain(alert.id);
    press("Enter");
    expect(f.onSend).not.toHaveBeenCalled();
    act(() => btn(/Open settings/)!.click());
    expect(f.onOpenSettings).toHaveBeenCalledTimes(1);
  });
});
