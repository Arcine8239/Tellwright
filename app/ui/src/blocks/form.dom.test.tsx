// @vitest-environment happy-dom
// t9-vf-01: a form saves each field it can and says which it can't. One value the schema refuses (a date
// with a five-digit year, a number that isn't finite) used to drop the whole patch while the form still
// said "Saved".
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "../i18n/locales/en/translation.json";
import { Block } from "./Block";
import type { Updater } from "./edits";
import type { BlockHostActions } from "./types";

vi.mock("./blocks.css", () => ({}));

beforeAll(async () => {
  await i18n.use(initReactI18next).init({
    lng: "en",
    resources: { en: { translation: en } },
    interpolation: { escapeValue: false },
  });
});

const FORM = {
  title: "Trip",
  fields: [
    { key: "place", label: "Place", kind: "text" },
    { key: "when", label: "When", kind: "date" },
    { key: "nights", label: "Nights", kind: "number" },
  ],
};

let root: Root;
let el: HTMLDivElement;
/** The host's stored fields: every updater the block hands over is applied to the latest, like the dashboard. */
let stored: Record<string, unknown>;
const actions: BlockHostActions = { sendJob: vi.fn(), openUrl: vi.fn(), copyText: vi.fn(), revealFile: vi.fn() };

function draw() {
  root.render(
    <Block
      type="form"
      fields={stored}
      variant="app"
      actions={actions}
      now={0}
      onChange={(u: Updater) => {
        stored = u(stored);
        draw();
      }}
    />,
  );
}

const input = (name: string) => el.querySelector<HTMLInputElement>(`[name="${name}"]`)!;
const status = () => el.querySelector(".wb-form-foot [aria-live]")?.textContent ?? "";
const errorOf = (name: string) => input(name).closest(".wb-field")?.querySelector(".wb-field-error")?.textContent ?? null;
const values = () => (stored.values ?? {}) as Record<string, unknown>;

const raw = new WeakSet<HTMLInputElement>();
/** Types into a field the way React sees it: the native value setter, then an input event. */
function type(name: string, value: string) {
  const node = input(name);
  const setter = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(node), "value")!.set!;
  act(() => {
    if (raw.has(node)) {
      delete (node as { value?: string }).value;
      raw.delete(node);
    }
    setter.call(node, value);
    // happy-dom empties a date with a five-digit year; WebView2 keeps it ("20250-01-01" is a valid
    // date string in HTML, years can have more than four digits). Report it the way the app's browser does.
    if (node.value !== value) {
      Object.defineProperty(node, "value", { configurable: true, get: () => value, set: () => {} });
      raw.add(node);
    }
    node.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
const blur = (name: string) =>
  act(() => {
    input(name).dispatchEvent(new FocusEvent("focusout", { bubbles: true }));
  });
const submit = () =>
  act(() => {
    el.querySelector("form")!.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
  });

beforeEach(() => {
  vi.clearAllMocks();
  stored = { ...FORM };
  el = document.createElement("div");
  document.body.append(el);
  root = createRoot(el);
  act(() => draw());
});

afterEach(() => {
  act(() => root.unmount());
  el.remove();
});

describe("a form with a value its field can't hold (t9-vf-01)", () => {
  it("saves the good fields, keeps the bad one out, and never says Saved", () => {
    type("place", "Port Ellery");
    type("when", "20250-01-01");
    submit();
    expect(values().place).toBe("Port Ellery");
    expect(values()).not.toHaveProperty("when");
    expect(status()).not.toBe(en.blocks.form.saved);
    expect(status()).toBe(en.blocks.form.notSaved);
    expect(errorOf("when")).toBe(en.blocks.form.invalid.date);
    expect(input("when").getAttribute("aria-invalid")).toBe("true");
  });

  it("refuses a number that isn't finite, with its own message", () => {
    type("nights", "1e999");
    submit();
    expect(values()).not.toHaveProperty("nights");
    expect(errorOf("nights")).toBe(en.blocks.form.invalid.number);
    expect(status()).toBe(en.blocks.form.notSaved);
  });

  it("shows the field's error when it loses focus, and keeps what the user typed", () => {
    type("when", "20250-01-01");
    blur("when");
    expect(errorOf("when")).toBe(en.blocks.form.invalid.date);
    expect(input("when").value).toBe("20250-01-01");
    expect(values()).not.toHaveProperty("when");
  });

  it("clears the error and saves once the value is fixed", () => {
    type("when", "20250-01-01");
    submit();
    type("when", "2025-01-01");
    submit();
    expect(values().when).toBe("2025-01-01");
    expect(errorOf("when")).toBeNull();
    expect(status()).toBe(en.blocks.form.saved);
  });

  it("does not send the job when a field can't be saved", () => {
    stored = { ...FORM, submit_job: "Book {place} on {when}" };
    act(() => draw());
    type("place", "Port Ellery");
    type("when", "20250-01-01");
    submit();
    expect(actions.sendJob).not.toHaveBeenCalled();
    expect(status()).toBe(en.blocks.form.notSaved);
  });

  it("still says Saved for a form that saved", () => {
    type("place", "Port Ellery");
    type("nights", "3");
    submit();
    expect(values()).toMatchObject({ place: "Port Ellery", nights: 3 });
    expect(status()).toBe(en.blocks.form.saved);
  });
});

/**
 * Chromium's number box (WebView2's engine): it keeps the text being typed, but its value is "" with
 * validity.badInput while that text isn't a number yet ("-", "2e"), and a value written by script that isn't a
 * number is dropped, wiping the typed text. happy-dom has none of this, so the node gets it here.
 */
function chromiumNumber(name: string) {
  const node = input(name);
  const isNum = (s: string) => /^-?(\d+\.?\d*|\.\d+)([eE][-+]?\d+)?$/.test(s);
  let text = node.value;
  Object.defineProperty(node, "value", {
    configurable: true,
    get: () => (isNum(text) ? text : ""),
    set: (v: unknown) => {
      text = isNum(String(v)) ? String(v) : "";
    },
  });
  Object.defineProperty(node, "validity", { configurable: true, get: () => ({ badInput: text !== "" && !isNum(text) }) });
  return {
    text: () => text,
    /** Types `s` one key at a time; `replace` is a user who selected the box's text first. */
    keys(s: string, replace = false) {
      [...s].forEach((ch, i) =>
        act(() => {
          text = replace && i === 0 ? ch : text + ch;
          node.dispatchEvent(new Event("input", { bubbles: true }));
        }),
      );
    },
  };
}

describe("a number field while the user is mid-number (vc-t9vf01-M1)", () => {
  it("keeps a minus typed over a number and saves the negative", () => {
    stored = { ...FORM, values: { nights: 3 } };
    act(() => draw());
    const box = chromiumNumber("nights");
    box.keys("-5", true);
    expect(box.text()).toBe("-5");
    submit();
    expect(values().nights).toBe(-5);
    expect(status()).toBe(en.blocks.form.saved);
  });

  it("keeps an exponent being typed", () => {
    const box = chromiumNumber("nights");
    box.keys("2e3");
    expect(box.text()).toBe("2e3");
    submit();
    expect(values().nights).toBe(2000);
  });

  it("keeps a decimal being typed", () => {
    const box = chromiumNumber("nights");
    box.keys("1.05");
    expect(box.text()).toBe("1.05");
    submit();
    expect(values().nights).toBe(1.05);
  });

  it("marks a box left holding text that isn't a number, and keeps the text", () => {
    const box = chromiumNumber("nights");
    box.keys("-");
    blur("nights");
    expect(errorOf("nights")).toBe(en.blocks.form.invalid.number);
    expect(box.text()).toBe("-");
    submit();
    expect(values()).not.toHaveProperty("nights");
    expect(status()).toBe(en.blocks.form.notSaved);
  });
});
