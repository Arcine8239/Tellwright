// @vitest-environment happy-dom
// Look review 1: no bottom strip, the version in the sidebar's foot, settings as rows without boxes,
// and a page head that can carry one fact and its actions.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { PageHeading } from "../PageHeading";
import { SettingContainer } from "../ui/SettingContainer";
import { SettingsGroup } from "../ui/SettingsGroup";
import Footer from "../footer";
import { SidebarVersion } from "./SidebarVersion";

const app = vi.hoisted(() => ({ version: "0.4.0" as unknown }));
vi.mock("@tauri-apps/api/app", () => ({ getVersion: async () => app.version }));
vi.mock("../footer/NoticeChip", () => ({ default: () => null }));
vi.mock("../footer/KeepDictationsIndicator", () => ({ KeepDictationsIndicator: () => null }));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
let host: HTMLDivElement;
let root: Root;
beforeEach(() => {
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
});
const show = (node: React.ReactNode) => act(async () => root.render(node));
const boxed = () => [...host.querySelectorAll("*")].filter((e) => /\bshadow-|\brounded-w-lg\b|\bbg-w-surface\b/.test(e.getAttribute("class") ?? ""));

// Stand-in words.
const ADD = "Add";
const HEAD = "Agent";

describe("no bottom strip", () => {
  it("with nothing to say the notice row is empty and carries no version", async () => {
    await show(<Footer />);
    expect(host.querySelector(".shell-notices")!.childElementCount).toBe(0);
    expect(host.textContent).toBe("");
  });
  it("the version sits in the sidebar's foot", async () => {
    await show(<SidebarVersion />);
    expect(host.textContent).toBe("v0.4.0");
  });
  // Look review d5586ae0: a lone "v" stood at the menu's foot. A host with no version yet can
  // answer with something that is not one (the browser mock answers an empty list).
  it("says nothing until a version is known", async () => {
    app.version = [];
    await show(<SidebarVersion />);
    expect(host.textContent).toBe("");
    app.version = "0.4.0";
  });
});

describe("settings rows", () => {
  it("a group is a heading and rows on one card, as on AI models", async () => {
    await show(
      <SettingsGroup title="Sound">
        <SettingContainer title="Volume" description="How loud" grouped>
          <input />
        </SettingContainer>
      </SettingsGroup>,
    );
    expect(host.querySelector(".w-group.divide-y")).not.toBeNull();
  });
  it("a row on its own is not a card either", async () => {
    await show(
      <SettingContainer title="Volume" description="How loud">
        <input />
      </SettingContainer>,
    );
    expect(boxed()).toEqual([]);
  });
});

describe("the page head", () => {
  it("shows one fact beside the title and the actions at the right", async () => {
    await show(
      <PageHeading fact="3 waiting for you" actions={<button type="button">{ADD}</button>}>
        {HEAD}
      </PageHeading>,
    );
    expect(host.querySelector("h1")!.textContent).toBe("Agent");
    expect(host.textContent).toContain("3 waiting for you");
    expect(host.querySelector("button")).not.toBeNull();
  });
});
