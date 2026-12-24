// @vitest-environment happy-dom
// vc-hunt-M21: the settings dropdown is a select-only combobox (WAI-ARIA APG): it has a name, the
// button is a combobox that points at its listbox and its active option, the options say which one
// is chosen, the arrow keys, Home and End move, Enter and Space choose, Escape closes, and Tab
// closes it without choosing and lets focus move on. Disabled options are skipped.
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";
import { Dropdown, type DropdownOption } from "./Dropdown";

const OPTIONS: DropdownOption[] = [
  { value: "marimba", label: "Marimba" },
  { value: "pop", label: "Pop" },
  { value: "bell", label: "Bell", disabled: true },
  { value: "chime", label: "Chime" },
];

// The next stop in the tab order, after the dropdown.
const AFTER = "After";

let picked: string[] = [];
let root: Root | null = null;
let host: HTMLElement;

beforeAll(async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.use(initReactI18next).init({
    resources: { en: { translation: en } },
    lng: "en",
    interpolation: { escapeValue: false },
  });
});
beforeEach(() => {
  picked = [];
  host = document.createElement("div");
  document.body.appendChild(host);
});
afterEach(async () => {
  await act(async () => root?.unmount());
  root = null;
  host.remove();
});

function Harness({ initial = "pop" }: { initial?: string }) {
  const [value, setValue] = useState(initial);
  return (
    <>
      <Dropdown
        label="Sound theme"
        options={OPTIONS}
        selectedValue={value}
        onSelect={(v) => {
          picked.push(v);
          setValue(v);
        }}
      />
      <button type="button" aria-label={AFTER} />
    </>
  );
}

const mount = async (initial?: string) => {
  root = createRoot(host);
  await act(async () => root!.render(<Harness initial={initial} />));
};
const combo = () => host.querySelector('[role="combobox"]') as HTMLButtonElement;
const listbox = () => host.querySelector('[role="listbox"]') as HTMLElement | null;
const options = () => [...host.querySelectorAll('[role="option"]')] as HTMLElement[];
const active = () => {
  const id = combo().getAttribute("aria-activedescendant");
  return id ? document.getElementById(id)?.textContent?.trim() : null;
};
const press = async (key: string) => {
  const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true });
  await act(async () => {
    combo().dispatchEvent(event);
  });
  return event;
};

describe("Dropdown looks like the app's other fields", () => {
  it("is the small field, rounded, not a square grey box", async () => {
    await mount();
    const classes = combo().classList;
    expect(classes.contains("w-input")).toBe(true);
    expect(classes.contains("w-input--sm")).toBe(true);
    // The field's own radius, ground and edge stand: nothing here paints over them.
    expect([...classes].filter((c) => /^(hover:)?(bg|border|rounded)-/.test(c))).toEqual([]);
  });
});

describe("Dropdown is an accessible select-only combobox (vc-hunt-M21)", () => {
  it("names the combobox and its listbox, and wires them together", async () => {
    await mount();
    const c = combo();
    expect(c).not.toBeNull();
    expect(c.getAttribute("aria-label")).toBe("Sound theme");
    expect(c.getAttribute("aria-expanded")).toBe("false");
    expect(c.textContent).toContain("Pop");

    await act(async () => c.click());
    expect(c.getAttribute("aria-expanded")).toBe("true");
    const list = listbox();
    expect(list).not.toBeNull();
    expect(c.getAttribute("aria-controls")).toBe(list!.id);
    expect(list!.getAttribute("aria-label")).toBe("Sound theme");
    expect(options().map((o) => o.textContent?.trim())).toEqual(["Marimba", "Pop", "Bell", "Chime"]);
    expect(options().map((o) => o.getAttribute("aria-selected"))).toEqual(["false", "true", "false", "false"]);
    expect(options()[2].getAttribute("aria-disabled")).toBe("true");
    // Opening puts the active option on the chosen one.
    expect(active()).toBe("Pop");
  });

  it("opens with the arrow keys, moves with Up, Down, Home and End, skipping disabled options", async () => {
    await mount("pop");
    combo().focus();
    const opened = await press("ArrowDown");
    expect(opened.defaultPrevented).toBe(true);
    expect(combo().getAttribute("aria-expanded")).toBe("true");
    expect(active()).toBe("Pop");

    await press("ArrowDown");
    expect(active()).toBe("Chime"); // Bell is disabled, so it's skipped
    await press("ArrowDown");
    expect(active()).toBe("Chime"); // the last option stays put
    await press("ArrowUp");
    expect(active()).toBe("Pop");
    await press("Home");
    expect(active()).toBe("Marimba");
    await press("End");
    expect(active()).toBe("Chime");
    expect(picked).toEqual([]); // moving chooses nothing
  });

  it("chooses the active option with Enter, and with Space", async () => {
    await mount("pop");
    combo().focus();
    await press("ArrowDown");
    await press("ArrowDown");
    const enter = await press("Enter");
    expect(enter.defaultPrevented).toBe(true);
    expect(picked).toEqual(["chime"]);
    expect(combo().getAttribute("aria-expanded")).toBe("false");
    expect(combo().textContent).toContain("Chime");

    await press(" ");
    expect(combo().getAttribute("aria-expanded")).toBe("true");
    await press("Home");
    await press(" ");
    expect(picked).toEqual(["chime", "marimba"]);
    expect(combo().getAttribute("aria-expanded")).toBe("false");
  });

  it("closes on Escape without choosing, and keeps focus on the combobox", async () => {
    await mount("pop");
    combo().focus();
    await press("ArrowDown");
    await press("ArrowDown");
    const esc = await press("Escape");
    expect(esc.defaultPrevented).toBe(true);
    expect(combo().getAttribute("aria-expanded")).toBe("false");
    expect(listbox()).toBeNull();
    expect(document.activeElement).toBe(combo());
    expect(picked).toEqual([]);
  });

  it("closes on Tab without choosing, and lets the Tab move focus on", async () => {
    await mount("pop");
    combo().focus();
    await press("ArrowDown");
    await press("ArrowDown");
    const tab = await press("Tab");
    expect(tab.defaultPrevented).toBe(false);
    expect(combo().getAttribute("aria-expanded")).toBe("false");
    expect(listbox()).toBeNull();
    expect(picked).toEqual([]);
  });

  it("jumps to an option by typing its first letters", async () => {
    await mount("marimba");
    combo().focus();
    await press("c");
    expect(combo().getAttribute("aria-expanded")).toBe("true");
    expect(active()).toBe("Chime");
    await press("Enter");
    expect(picked).toEqual(["chime"]);
  });

  it("chooses an option by mouse, and a disabled option can't be chosen", async () => {
    await mount("pop");
    await act(async () => combo().click());
    await act(async () => options()[2].click());
    expect(picked).toEqual([]);
    await act(async () => options()[3].click());
    expect(picked).toEqual(["chime"]);
    expect(combo().getAttribute("aria-expanded")).toBe("false");
  });
});
