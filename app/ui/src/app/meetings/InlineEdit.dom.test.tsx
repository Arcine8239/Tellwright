// @vitest-environment happy-dom
// cl-audit-MT2 (CL's audit of Meetings at bfa4a941): after an inline rename ends from the keyboard
// (Enter saves, Esc cancels) focus goes back to the text's button, so a keyboard user isn't dropped
// to the top of the page. A rename that ends because the user moved elsewhere leaves focus there.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { InlineEdit } from "./InlineEdit";

let root: Root;
let host: HTMLElement;
let onSave: ReturnType<typeof vi.fn>;

beforeAll(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
});

beforeEach(() => {
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  onSave = vi.fn(async () => {});
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

const open = async () => {
  await act(async () =>
    root.render(
      <>
        <InlineEdit value="Ada" label="Rename Ada" inputLabel="Speaker name" onSave={onSave} />
        <button type="button" aria-label="elsewhere" />
      </>,
    ),
  );
  const button = host.querySelector<HTMLButtonElement>('button[aria-label="Rename Ada"]')!;
  await act(async () => button.click());
  await act(async () => {});
  return host.querySelector<HTMLInputElement>('input[aria-label="Speaker name"]')!;
};

const type = (input: HTMLInputElement, value: string) =>
  act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });

const key = (input: HTMLInputElement, k: string) =>
  act(async () => {
    input.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true }));
  });

const renameButton = () => host.querySelector<HTMLButtonElement>('button[aria-label="Rename Ada"]');

describe("InlineEdit gives focus back after a rename (cl-audit-MT2)", () => {
  it("focuses the button again after Enter saves", async () => {
    const input = await open();
    await type(input, "Ada Lovelace");
    await key(input, "Enter");
    await act(async () => {});
    expect(onSave).toHaveBeenCalledWith("Ada Lovelace");
    expect(renameButton()).not.toBeNull();
    expect(document.activeElement).toBe(renameButton());
  });

  it("focuses the button again after Esc cancels", async () => {
    const input = await open();
    await type(input, "Ada Lovelace");
    await key(input, "Escape");
    await act(async () => {});
    expect(onSave).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(renameButton());
  });

  it("leaves focus where the user moved it when the field loses focus", async () => {
    const input = await open();
    await type(input, "Ada Lovelace");
    const elsewhere = host.querySelector<HTMLButtonElement>('button[aria-label="elsewhere"]')!;
    await act(async () => elsewhere.focus());
    await act(async () => {});
    expect(document.activeElement).toBe(elsewhere);
  });
});
