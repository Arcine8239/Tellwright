/* eslint-disable i18next/no-literal-string -- test fixtures, never shown to users */
import { renderToStaticMarkup as html } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import {
  Badge,
  Button,
  Chip,
  EmptyState,
  Glass,
  Kbd,
  ModeChip,
  Progress,
  Pulse,
  Segmented,
  StatusDot,
  Switch,
  TextField,
  Waveform,
} from "./index";

describe("Button", () => {
  it("defaults to secondary, type=button", () => {
    const out = html(<Button>Save</Button>);
    expect(out).toContain('class="w-btn w-btn--secondary"');
    expect(out).toContain('type="button"');
  });
  it("loading is busy and aria-disabled but keeps focus and its label", () => {
    const out = html(<Button variant="primary" loading>Accept</Button>);
    expect(out).toContain('aria-busy="true"');
    expect(out).toContain('aria-disabled="true"');
    // A native disabled button drops keyboard focus mid-task (T9-09).
    expect(out).not.toMatch(/\sdisabled=""/);
    expect(out).toContain("Accept");
    expect(out).toContain("w-spinner");
  });
  it("a loading button ignores clicks", () => {
    let clicks = 0;
    // Call the forwardRef's render directly: no DOM needed to see which click handler it wires up.
    type Clickable = { props: { onClick: (e: { preventDefault(): void }) => void } };
    const render = (Button as unknown as { render: (p: object, r: null) => Clickable }).render;
    render({ loading: true, onClick: () => clicks++, children: "Go" }, null).props.onClick({ preventDefault() {} });
    expect(clicks).toBe(0);
    render({ onClick: () => clicks++, children: "Go" }, null).props.onClick({ preventDefault() {} });
    expect(clicks).toBe(1);
  });
  it("disabled still disables natively", () => {
    expect(html(<Button disabled>Save</Button>)).toMatch(/\sdisabled=""/);
  });
  it("icon-only needs a label", () => {
    const out = html(<Button icon={<svg />} label="Close" />);
    expect(out).toContain('aria-label="Close"');
    expect(out).toContain("w-btn--icon");
  });
});

describe("chips and status", () => {
  it("ModeChip takes the mode's hue", () => {
    expect(html(<ModeChip mode="Email" />)).toContain('data-hue="cobalt"');
    expect(html(<ModeChip mode="Email" />)).toContain(">Email<");
  });
  it("Chip as a toggle is a pressed button", () => {
    const out = html(<Chip hue="amber" pressed onClick={() => {}}>Notes</Chip>);
    expect(out).toContain("<button");
    expect(out).toContain('aria-pressed="true"');
  });
  it("Badge caps at 99+ and hides zero", () => {
    expect(html(<Badge count={120} />)).toContain("99+");
    expect(html(<Badge count={0} />)).toBe("");
  });
  it("StatusDot live", () => {
    expect(html(<StatusDot hue="foam" live>Work mode on</StatusDot>)).toContain("w-status--live");
  });
});

describe("controls", () => {
  it("Switch is role=switch with state", () => {
    const out = html(<Switch checked label="Work mode" onChange={() => {}} />);
    expect(out).toContain('role="switch"');
    expect(out).toContain('aria-checked="true"');
    expect(out).toContain('aria-label="Work mode"');
  });
  it("Segmented is a radiogroup", () => {
    const out = html(
      <Segmented label="Theme" value="dark" onChange={() => {}} options={[{ value: "light", label: "Light" }, { value: "dark", label: "Dark" }]} />,
    );
    expect(out).toContain('role="radiogroup"');
    expect(out.match(/aria-checked="true"/g)?.length).toBe(1);
  });
  it("TextField wires label, hint and error", () => {
    const out = html(<TextField label="Name" hint="As it shows" error="Required" />);
    expect(out).toContain("<label");
    expect(out).toContain('aria-invalid="true"');
    expect(out).toContain("aria-describedby=");
    expect(out).toContain("Required");
  });
  it("Kbd splits combos", () => {
    expect(html(<Kbd keys="Ctrl+Shift+Space" />).match(/w-kbd"/g)?.length).toBe(3);
  });
});

describe("feedback", () => {
  it("Glass pill", () => {
    expect(html(<Glass pill>hi</Glass>)).toContain("w-glass w-glass--pill");
  });
  it("Pulse marks pulsing", () => {
    expect(html(<Pulse pulsing>x</Pulse>)).toContain('data-pulsing="true"');
  });
  it("Waveform renders one bar per level, clamped", () => {
    const out = html(<Waveform levels={[0, 0.5, 2]} />);
    expect(out.match(/w-wave__bar/g)?.length).toBe(3);
    expect(out).toContain("--level:1");
    expect(out).toContain('aria-hidden="true"');
  });
  it("Progress is a progressbar", () => {
    const out = html(<Progress value={40} label="Loading model" />);
    expect(out).toContain('role="progressbar"');
    expect(out).toContain('aria-valuenow="40"');
  });
  it("EmptyState renders action", () => {
    expect(html(<EmptyState title="No meetings yet" action={<Button>Start</Button>} />)).toContain("No meetings yet");
  });
});

describe("primitives.css", () => {
  it("lets a chip's own data-hue win over its defaults", () => {
    // A `.w-chip { --h: … }` rule ties [data-hue] on specificity and, coming later, turned every chip neutral.
    const css = readFileSync(resolve(__dirname, "../primitives.css"), "utf8");
    const chip = /\n\.w-chip \{([^}]*)\}/.exec(css)?.[1] ?? "";
    expect(chip).not.toMatch(/--h(-tint|-ink)?:/);
    expect(css).toMatch(/:where\(\.w-chip\) \{[^}]*--h:/);
  });
});

describe("focus stays visible (T9-01)", () => {
  const css = readFileSync(resolve(__dirname, "../primitives.css"), "utf8");
  it("the ring is an outline, so state box-shadows can't hide it", () => {
    const rule = /\[data-w-root\] :focus-visible \{([^}]*)\}/.exec(css)?.[1] ?? "";
    // Daylight: focus takes its place's colour, 3px (tokens.test.ts measures it on every ground).
    expect(rule).toMatch(/outline:\s*3px solid var\(--w-area-ink\)/);
    expect(rule).toMatch(/outline-offset:\s*2px/);
    expect(rule).not.toMatch(/outline:\s*none|box-shadow/);
  });
  it("no rule removes the outline outright (High Contrast keeps a transparent one)", () => {
    expect(css).not.toMatch(/outline:\s*none/);
  });
  it("text inputs mark focus with an ink border and a transparent outline", () => {
    const body = /\.w-input:focus-visible,\s*\.w-textarea:focus-visible \{([^}]*)\}/.exec(css)?.[1] ?? "";
    expect(body).toMatch(/outline:\s*2px solid transparent/);
    expect(body).toMatch(/border-color:\s*var\(--w-action\)/);
  });
  it("an invalid field still shows focus: its red border can't hide it (I-1)", () => {
    const sel = /\.w-input\[aria-invalid="true"\]:focus-visible,\s*\.w-textarea\[aria-invalid="true"\]:focus-visible \{([^}]*)\}/;
    const body = sel.exec(css)?.[1] ?? "";
    expect(body).toMatch(/outline:\s*2px solid var\(--w-action\)/);
    expect(body).toMatch(/outline-offset:\s*2px/);
    // It must come after the plain invalid rule, or that rule's later border wins the cascade.
    expect(css.search(sel)).toBeGreaterThan(css.indexOf('.w-textarea[aria-invalid="true"] {'));
  });
});
