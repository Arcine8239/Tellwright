// @vitest-environment happy-dom
// Daylight's list, row, tile and page: what each is to a keyboard and a screen reader.
import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { Group, Row } from "./Group";
import { Page, Tile } from "./Page";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const WORDS = { title: "Launch standup", sub: "Alex and Mei", group: "Today", page: "Meetings", lede: "Every call." };
let host: HTMLDivElement;
let root: Root;
const show = (el: ReactElement) => act(() => root.render(el));
const one = <T extends Element>(sel: string) => host.querySelector<T>(sel)!;

beforeEach(() => {
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

describe("Row", () => {
  it("with onClick is a button that says its title and what is under it", () => {
    let pressed = 0;
    show(<Row title={WORDS.title} sub={WORDS.sub} onClick={() => pressed++} current />);
    const row = one<HTMLButtonElement>("button.w-row");
    expect(row.textContent).toBe(WORDS.title + WORDS.sub);
    const said = (attr: string) => document.getElementById(row.getAttribute(attr)!)!.textContent;
    expect(said("aria-labelledby")).toBe(WORDS.title);
    expect(said("aria-describedby")).toBe(WORDS.sub);
    expect(row.getAttribute("aria-current")).toBe("true");
    act(() => row.click());
    expect(pressed).toBe(1);
  });

  it("without onClick is not pressable", () => {
    show(<Row title={WORDS.title} />);
    expect(host.querySelector("button")).toBeNull();
    expect(one(".w-row").textContent).toBe(WORDS.title);
  });
});

describe("Group, Tile and Page", () => {
  it("a titled group is named by its heading", () => {
    show(
      <Group title={WORDS.group}>
        <Row title={WORDS.title} />
      </Group>,
    );
    const name = one("section").getAttribute("aria-labelledby")!;
    expect(document.getElementById(name)!.textContent).toBe(WORDS.group);
  });

  it("a tile is decoration", () => {
    show(<Tile area="meetings">{null}</Tile>);
    expect(one('[data-tile="meetings"]').getAttribute("aria-hidden")).toBe("true");
  });

  it("a page has one h1 and its lead sentence", () => {
    show(<Page title={WORDS.page} lede={WORDS.lede} width="read" />);
    expect(one("h1").textContent).toBe(WORDS.page);
    expect(one(".w-lede").textContent).toBe(WORDS.lede);
    expect(one(".w-column").getAttribute("data-width")).toBe("read");
  });
});
