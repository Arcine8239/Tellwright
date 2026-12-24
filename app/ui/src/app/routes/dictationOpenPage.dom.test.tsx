// @vitest-environment happy-dom
// t6 tray-followups: the tray's "A model didn't load" opens Dictation › Models. App hands the route
// an openPage request; each new request (a fresh n) shows its page, even after the user moved on.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, expect, test, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";

vi.mock("@/ipc", () => ({
  ipc: { settings: { listModes: () => Promise.resolve({ status: "ok", data: ["general"] }) } },
}));
const { stub } = vi.hoisted(() => ({
  stub: (name: string) => () => ({ [name]: () => <p data-page={name}>{name}</p> }),
}));
vi.mock("../dictation/Apps", stub("Apps"));
vi.mock("../dictation/Home", () => ({
  DictationHome: ({ onOpen, onOpenMode }: { onOpen: (page: string) => void; onOpenMode: (mode: string) => void }) => (
    <>
      <button data-page="Home" onClick={() => onOpen("keybinds")} />
      <button data-open-mode onClick={() => onOpenMode("email")} />
    </>
  ),
}));
vi.mock("../dictation/Keybinds", stub("Keybinds"));
vi.mock("../dictation/Models", stub("Models"));
vi.mock("../dictation/Modes", () => ({
  Modes: ({ onOpenRulesheet }: { onOpenRulesheet: () => void }) => (
    <button data-page="Modes" data-rules onClick={onOpenRulesheet} />
  ),
}));
vi.mock("../dictation/Rulesheet", stub("Rulesheet"));

import { DictationRoute } from "./dictation";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
beforeAll(async () => {
  await i18n.use(initReactI18next).init({ lng: "en", resources: { en: { translation: en } } });
});
afterEach(() => {
  act(() => root?.unmount());
  document.body.innerHTML = "";
});

const shown = () => document.querySelector("[data-page]")?.getAttribute("data-page");
const render = async (node: React.ReactNode) => {
  await act(async () => root.render(node));
};
const mount = async (node: React.ReactNode) => {
  const el = document.createElement("div");
  document.body.append(el);
  root = createRoot(el);
  await render(node);
};

const back = () =>
  [...document.querySelectorAll("button")].find((b) => b.textContent === en.dictationSettings.nav.back) as HTMLButtonElement;

test("without a request the tab opens on its home page, with no Back", async () => {
  await mount(<DictationRoute />);
  expect(shown()).toBe("Home");
  expect(back()).toBeUndefined();
});

test("Back from a mode's rules returns to that mode, then home", async () => {
  await mount(<DictationRoute />);
  await act(async () => (document.querySelector("[data-open-mode]") as HTMLButtonElement).click());
  await act(async () => (document.querySelector("[data-rules]") as HTMLButtonElement).click());
  expect(shown()).toBe("Rulesheet");
  await act(async () => back().click());
  expect(shown()).toBe("Modes");
  await act(async () => back().click());
  expect(shown()).toBe("Home");
});

test("a row opens its page, and Back returns", async () => {
  await mount(<DictationRoute />);
  await act(async () => (document.querySelector("[data-page=Home]") as HTMLButtonElement).click());
  expect(shown()).toBe("Keybinds");
  await act(async () => back().click());
  expect(shown()).toBe("Home");
});

test("a request opens its page", async () => {
  await mount(<DictationRoute openPage={{ page: "models", n: 1 }} />);
  expect(shown()).toBe("Models");
  expect(back()).toBeDefined();
});

test("a new request re-opens the page after the user moved; the same request doesn't pull them back", async () => {
  const req = { page: "models" as const, n: 1 };
  await mount(<DictationRoute openPage={req} />);
  await act(async () => back().click());
  expect(shown()).toBe("Home");
  await render(<DictationRoute openPage={req} />);
  expect(shown()).toBe("Home");
  await render(<DictationRoute openPage={{ page: "models", n: 2 }} />);
  expect(shown()).toBe("Models");
});
