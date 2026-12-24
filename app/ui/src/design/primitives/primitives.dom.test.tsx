// @vitest-environment happy-dom
/* eslint-disable i18next/no-literal-string -- test fixtures, never shown to users */
// T9-08: the primitives' interactions in a real DOM (keys, clicks, the error link), and T9-10's polish.
import { act, createRef, useState, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Button, Chip, Kbd, Segmented, Switch, TextField } from "./index";

let root: Root;
let el: HTMLDivElement;
const show = (node: ReactNode) => act(() => root.render(node));
const q = <T extends Element = HTMLElement>(sel: string) => el.querySelector<T>(sel)!;
const all = (sel: string) => [...el.querySelectorAll<HTMLElement>(sel)];
const key = (target: Element, k: string) =>
  act(() => void target.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true })));
const click = (target: Element) => act(() => (target as HTMLElement).click());

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  el = document.createElement("div");
  document.body.append(el);
  root = createRoot(el);
});
afterEach(() => {
  act(() => root.unmount());
  el.remove();
});

const OPTIONS = [
  { value: "a", label: "Alpha" },
  { value: "b", label: "Beta" },
  { value: "c", label: "Gamma" },
] as const;

function Picker({ start }: { start: string }) {
  const [v, setV] = useState(start);
  return <Segmented label="Pick" value={v} options={OPTIONS as never} onChange={setV} />;
}
const checked = () => all('[role="radio"]').findIndex((b) => b.getAttribute("aria-checked") === "true");
const focused = () => all('[role="radio"]').indexOf(document.activeElement as HTMLElement);

describe("Segmented (T9-08, T9-10)", () => {
  it("a hint is a second line: the radio is named by its label and described by the hint", async () => {
    const options = [
      { value: "a", label: "Alpha", hint: "first of them" },
      { value: "b", label: "Beta" },
    ];
    await show(<Segmented label="Pick" value="a" options={options} onChange={() => {}} />);
    const [a, b] = all('[role="radio"]');
    const text = (id: string | null) => document.getElementById(id!)!.textContent;
    expect(text(a.getAttribute("aria-labelledby"))).toBe("Alpha");
    expect(text(a.getAttribute("aria-describedby"))).toBe("first of them");
    expect(b.hasAttribute("aria-labelledby")).toBe(false);
    expect(b.textContent).toBe("Beta");
  });
  it("arrow keys move the choice and the focus, wrapping at the ends", async () => {
    await show(<Picker start="a" />);
    await key(q('[role="radio"]'), "ArrowRight");
    expect([checked(), focused()]).toEqual([1, 1]);
    await key(document.activeElement!, "ArrowDown");
    await key(document.activeElement!, "ArrowRight");
    expect([checked(), focused()]).toEqual([0, 0]);
    await key(document.activeElement!, "ArrowLeft");
    expect([checked(), focused()]).toEqual([2, 2]);
  });

  it("a click picks an option", async () => {
    await show(<Picker start="a" />);
    await click(all('[role="radio"]')[2]);
    expect(checked()).toBe(2);
  });

  it("T9-10: Home and End jump to the first and last option", async () => {
    await show(<Picker start="b" />);
    await key(all('[role="radio"]')[1], "End");
    expect([checked(), focused()]).toEqual([2, 2]);
    await key(document.activeElement!, "Home");
    expect([checked(), focused()]).toEqual([0, 0]);
  });

  it("T9-10: with a value that matches no option, the first option still takes the Tab focus", async () => {
    await show(<Segmented label="Pick" value="zzz" options={OPTIONS as never} onChange={() => {}} />);
    expect(all('[role="radio"]').map((b) => b.tabIndex)).toEqual([0, -1, -1]);
  });

  it("CL-L2: with no option picked, the arrows start at the ends: right picks the first, left the last", async () => {
    const onChange = vi.fn();
    await show(<Segmented label="Pick" value="zzz" options={OPTIONS as never} onChange={onChange} />);
    await key(q('[role="radio"]'), "ArrowRight");
    expect(onChange).toHaveBeenLastCalledWith("a");
    await key(q('[role="radio"]'), "ArrowLeft");
    expect(onChange).toHaveBeenLastCalledWith("c");
  });

  it("CL-L1: a caller's onKeyDown runs too, and the arrow keys still move the choice", async () => {
    const onKeyDown = vi.fn();
    function Keyed() {
      const [v, setV] = useState("a");
      return <Segmented label="Pick" value={v} options={OPTIONS as never} onChange={setV} onKeyDown={onKeyDown} />;
    }
    await show(<Keyed />);
    await key(q('[role="radio"]'), "ArrowRight");
    expect(onKeyDown).toHaveBeenCalledTimes(1);
    expect(checked()).toBe(1);
  });

  it('T9-10: an option value with quotes in it still moves the focus', async () => {
    const opts = [
      { value: 'say "hi"', label: "Hi" },
      { value: "x]y", label: "XY" },
    ];
    function Odd() {
      const [v, setV] = useState(opts[0].value);
      return <Segmented label="Pick" value={v} options={opts} onChange={setV} />;
    }
    await show(<Odd />);
    await key(q('[role="radio"]'), "ArrowRight");
    expect([checked(), focused()]).toEqual([1, 1]);
  });

  it("T9-10: passes a ref and other props to its group", async () => {
    const ref = createRef<HTMLDivElement>();
    await show(<Segmented ref={ref} id="seg" data-x="1" label="Pick" value="a" options={OPTIONS as never} onChange={() => {}} />);
    expect(ref.current).toBe(q('[role="radiogroup"]'));
    expect(ref.current?.id).toBe("seg");
    expect(ref.current?.dataset.x).toBe("1");
  });
});

describe("Switch (T9-08, T9-10)", () => {
  it("a click asks for the other state; a disabled switch asks nothing", async () => {
    const onChange = vi.fn();
    await show(<Switch checked={false} onChange={onChange} label="Sound" />);
    await click(q('[role="switch"]'));
    expect(onChange).toHaveBeenCalledWith(true);
    await show(<Switch checked onChange={onChange} label="Sound" />);
    await click(q('[role="switch"]'));
    expect(onChange).toHaveBeenLastCalledWith(false);
    onChange.mockClear();
    await show(<Switch checked onChange={onChange} label="Sound" disabled />);
    await click(q('[role="switch"]'));
    expect(onChange).not.toHaveBeenCalled();
  });

  it("CL-L1: a caller's onClick runs too, and the switch still toggles", async () => {
    const onClick = vi.fn();
    const onChange = vi.fn();
    await show(<Switch checked={false} onChange={onChange} onClick={onClick} label="Sound" />);
    await click(q('[role="switch"]'));
    expect(onClick).toHaveBeenCalledTimes(1);
    expect(onChange).toHaveBeenCalledWith(true);
  });

  it("CL-L1: a caller's props can't replace the switch's role or state", async () => {
    await show(<Switch checked onChange={() => {}} label="Sound" {...({ role: "button", "aria-checked": false } as object)} />);
    const sw = q("button");
    expect([sw.getAttribute("role"), sw.getAttribute("aria-checked")]).toEqual(["switch", "true"]);
  });

  it("T9-10: passes a ref and other props to its button", async () => {
    const ref = createRef<HTMLButtonElement>();
    await show(<Switch ref={ref} id="sw" data-x="1" checked={false} onChange={() => {}} label="Sound" />);
    expect(ref.current).toBe(q('[role="switch"]'));
    expect([ref.current?.id, ref.current?.dataset.x]).toEqual(["sw", "1"]);
  });
});

describe("Chip (T9-08, T9-10)", () => {
  it("with onClick it is a toggle button that reports its pressed state", async () => {
    function Filter() {
      const [on, setOn] = useState(false);
      return (
        <Chip pressed={on} onClick={() => setOn(!on)}>
          Flagged
        </Chip>
      );
    }
    await show(<Filter />);
    const chip = q("button.w-chip");
    expect(chip.getAttribute("aria-pressed")).toBe("false");
    await click(chip);
    expect(chip.getAttribute("aria-pressed")).toBe("true");
  });

  it("CL-L1: a caller's aria-pressed can't replace the chip's own", async () => {
    await show(
      <Chip pressed onClick={() => {}} aria-pressed={false}>
        Flagged
      </Chip>,
    );
    expect(q("button.w-chip").getAttribute("aria-pressed")).toBe("true");
  });

  it("T9-10: passes a ref and other props to the button or the label", async () => {
    const ref = createRef<HTMLElement>();
    await show(
      <Chip ref={ref} id="c1" data-x="1" onClick={() => {}}>
        Tag
      </Chip>,
    );
    expect(ref.current).toBe(q("button.w-chip"));
    expect([ref.current?.id, ref.current?.dataset.x]).toEqual(["c1", "1"]);
    await show(
      <Chip ref={ref} id="c2">
        Tag
      </Chip>,
    );
    expect(ref.current).toBe(q("span.w-chip"));
    expect(ref.current?.id).toBe("c2");
  });
});

describe("Button (T9-08)", () => {
  it("a loading button swallows clicks; a normal one passes them on", async () => {
    const onClick = vi.fn();
    await show(
      <Button loading onClick={onClick}>
        Save
      </Button>,
    );
    await click(q("button"));
    expect(onClick).not.toHaveBeenCalled();
    await show(<Button onClick={onClick}>Save</Button>);
    await click(q("button"));
    expect(onClick).toHaveBeenCalledTimes(1);
  });
});

describe("TextField (T9-08, T9-10)", () => {
  it("aria-describedby points at the error, else at the hint", async () => {
    await show(<TextField label="Port" hint="From Tellwright's Settings" error="Use a number from 1 to 65535" />);
    const input = q<HTMLInputElement>("input");
    expect(input.getAttribute("aria-invalid")).toBe("true");
    expect(document.getElementById(input.getAttribute("aria-describedby")!)?.textContent).toBe("Use a number from 1 to 65535");
    await show(<TextField label="Port" hint="From Tellwright's Settings" />);
    expect(document.getElementById(q("input").getAttribute("aria-describedby")!)?.textContent).toBe("From Tellwright's Settings");
    expect(q<HTMLLabelElement>("label").htmlFor).toBe(q("input").id);
  });

  it("T9-10: a caller's own aria-describedby is kept alongside the error", async () => {
    await show(
      <>
        <p id="extra">Saved on this PC only</p>
        <TextField label="Token" aria-describedby="extra" error="Paste the whole code" />
      </>,
    );
    const ids = q("input").getAttribute("aria-describedby")!.split(" ");
    expect(ids).toContain("extra");
    expect(ids.map((id) => document.getElementById(id)?.textContent)).toContain("Paste the whole code");
  });
});

describe("Kbd (T9-10)", () => {
  it("reads a plus key as Plus, not as nothing", async () => {
    await show(<Kbd keys="Ctrl++" />);
    expect(all("kbd").map((k) => k.textContent)).toEqual(["Ctrl", "+"]);
    expect(q(".w-kbd-group").getAttribute("aria-label")).toBe("Ctrl plus Plus");
    await show(<Kbd keys="Ctrl+Shift+Space" />);
    expect(all("kbd").map((k) => k.textContent)).toEqual(["Ctrl", "Shift", "Space"]);
  });
});

describe("reduced motion (T9-10)", () => {
  const css = readFileSync(resolve(__dirname, "../primitives.css"), "utf8").replace(/\r\n/g, "\n");
  it("the settle and glide entrances only fade: no scale and no slide", () => {
    for (const name of ["w-settle-in", "w-glide-in"]) {
      // The last keyframes of that name win: they must be the ones inside a reduced-motion block.
      const last = css.lastIndexOf(`@keyframes ${name} {`);
      const at = css.lastIndexOf("@media (prefers-reduced-motion: reduce)", last);
      const end = css.indexOf("\n}\n", at);
      expect(at).toBeGreaterThan(0);
      expect(end, `${name} has a later definition outside reduced motion`).toBeGreaterThan(last);
      const reduced = css.slice(at, end);
      const frames = reduced.match(new RegExp(`@keyframes ${name} \\{[^}]*\\}`))?.[0];
      expect(frames, name).toBeTruthy();
      expect(frames).toContain("opacity");
      expect(frames).not.toMatch(/scale|translate/);
    }
  });
});
