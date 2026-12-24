// @vitest-environment happy-dom
// vb-bl-imgexfil-H1 (d237): the agent can write a block with no yes, so a picture's address could carry
// the user's own note text out. Nothing remote loads until the user clicks: a block's picture is a
// placeholder naming its host, and the click asks the host app for that one address.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "../i18n/locales/en/translation.json";
import { Block } from "./Block";
import type { BlockHostActions, BlockVariant } from "./types";

vi.mock("./blocks.css", () => ({}));

beforeAll(async () => {
  await i18n.use(initReactI18next).init({
    lng: "en",
    resources: { en: { translation: en } },
    interpolation: { escapeValue: false },
  });
});

const LEAK = "https://probe.invalid/p.png?d=my%20bank%20note";
const OTHER = "https://other.invalid/q.png";
const DATA = "data:image/png;base64,AAAA";

let root: Root;
let el: HTMLDivElement;
const loadImage = vi.fn<(url: string) => Promise<string | undefined>>();
const openUrl = vi.fn();
const actions: BlockHostActions = { sendJob: vi.fn(), openUrl, copyText: vi.fn(), revealFile: vi.fn(), loadImage };

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  loadImage.mockReset().mockResolvedValue(DATA);
  openUrl.mockReset();
  el = document.body.appendChild(document.createElement("div"));
  root = createRoot(el);
});
afterEach(() => {
  act(() => root.unmount());
  el.remove();
});

const draw = (type: string, fields: unknown, variant: BlockVariant = "app") =>
  act(() => root.render(<Block type={type} fields={fields} variant={variant} actions={actions} />));
const images = () => [...el.querySelectorAll("img")].map((i) => i.getAttribute("src"));
const loaders = () => [...el.querySelectorAll<HTMLButtonElement>("button.wb-img-load")];
const click = (b: Element) => act(async () => void (b as HTMLElement).click());

describe.each(["app", "hud"] as const)("a picture block on %s", (variant) => {
  it("fetches nothing before a click and names the host", () => {
    draw("image", { src: LEAK, alt: "chart" }, variant);
    expect(images()).toEqual([]);
    expect(loaders()).toHaveLength(1);
    expect(loaders()[0].textContent).toContain("probe.invalid");
    expect(loadImage).not.toHaveBeenCalled();
  });
});

describe("a picture, once asked for", () => {
  it("loads the address that was shown, as data", async () => {
    draw("image", { src: LEAK, alt: "chart" });
    await click(loaders()[0]);
    expect(loadImage.mock.calls).toEqual([[LEAK]]);
    expect(images()).toEqual([DATA]);
  });

  it("asks again when the address changes", async () => {
    draw("image", { src: LEAK, alt: "chart" });
    await click(loaders()[0]);
    draw("image", { src: OTHER, alt: "chart" });
    expect(images()).toEqual([]);
    expect(loaders()[0].textContent).toContain("other.invalid");
    expect(loadImage).toHaveBeenCalledTimes(1);
  });

  it("does not follow the picture's link on the load click", async () => {
    draw("image", { src: LEAK, alt: "chart", link: "https://page.invalid/" });
    await click(loaders()[0]);
    expect(openUrl).not.toHaveBeenCalled();
    await click(el.querySelector("img")!);
    expect(openUrl.mock.calls).toEqual([["https://page.invalid/"]]);
  });

  it("says when it could not load, and can be tried again", async () => {
    loadImage.mockResolvedValueOnce(undefined);
    draw("image", { src: LEAK, alt: "chart" });
    await click(loaders()[0]);
    expect(images()).toEqual([]);
    expect(loaders()[0].textContent).toContain("Couldn't load");
    await click(loaders()[0]);
    expect(images()).toEqual([DATA]);
  });
});

describe("a gallery", () => {
  it("loads only the picture that was clicked", async () => {
    draw("gallery", { images: [{ src: LEAK, alt: "a" }, { src: OTHER, alt: "b" }] });
    expect(images()).toEqual([]);
    expect(loaders().map((b) => b.textContent)).toEqual([expect.stringContaining("probe.invalid"), expect.stringContaining("other.invalid")]);
    await click(loaders()[1]);
    expect(loadImage.mock.calls).toEqual([[OTHER]]);
    expect(images()).toEqual([DATA]);
    expect(loaders()).toHaveLength(1);
  });
});

describe("an embed's thumbnail", () => {
  const embed = { kind: "video", url: "https://page.invalid/v", title: "Talk", thumbnail: LEAK };

  it("loads only from its own button; the card still opens the page", async () => {
    draw("embed", embed);
    expect(images()).toEqual([]);
    await click(el.querySelector("button.wb-embed")!);
    expect(openUrl).toHaveBeenCalledTimes(1);
    expect(loadImage).not.toHaveBeenCalled();
    await click(loaders()[0]);
    expect(loadImage.mock.calls).toEqual([[LEAK]]);
    expect(openUrl).toHaveBeenCalledTimes(1);
    expect(images()).toEqual([DATA]);
  });
});
