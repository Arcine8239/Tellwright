/* eslint-disable i18next/no-literal-string -- dev-only gallery, never shipped or translated */
// Dev-only gallery of every block, app and HUD, plus the states. Not in the production build.
// Run: npx vite --port 5291, then open /src/blocks/gallery/index.html. ?theme=dark&view=blocks&only=time or &only=timer,table (also with view=stress), &dir=rtl; view is home, states, motion, blocks, pinned, stress, dates or mixed
import "../../App.css"; // first, as in the app: it sets the layer order
import { StrictMode, useState } from "react";
import { createRoot } from "react-dom/client";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "../../i18n/locales/en/translation.json";
import { Block } from "../Block";
import { BLOCKS } from "../catalogue";
import { CATEGORIES } from "../schema/common";
import type { BlockHostActions } from "../types";
import { HOME_BLOCKS, richSamples, dateSamples, mixedSamples, stressSamples, type Sample } from "./samples";
import "../../app/dashboard/hud.css";
import "./gallery.css";

void i18n.use(initReactI18next).init({
  lng: "en",
  resources: { en: { translation: en } },
  interpolation: { escapeValue: false },
});

const params = new URLSearchParams(location.search);
if (params.get("theme")) document.documentElement.dataset.theme = params.get("theme")!;
if (params.get("dir")) document.documentElement.dir = params.get("dir")!;
const view = params.get("view");
const only = params.get("only")?.split(",");

const log = (what: string) => (v: string) => console.info(`[gallery] ${what}:`, v);
const actions: BlockHostActions = {
  sendJob: log("sendJob"),
  openUrl: log("openUrl"),
  copyText: log("copyText"),
  revealFile: log("revealFile"),
};

function Live({ type, initial, variant }: { type: string; initial: Record<string, unknown>; variant: "app" | "hud" }) {
  const [fields, setFields] = useState(initial);
  return <Block type={type} fields={fields} variant={variant} actions={actions} onChange={setFields} />;
}

const now = Date.now();
const RICH = richSamples(now);
const sizeOf = (type: string) => BLOCKS.find((b) => b.type === type)?.size ?? "s";
const rich = (type: string, more: object = {}): Sample => ({ type, fields: { ...RICH[type], ...more } });

const HARD = stressSamples(now).filter((b) => !only || only.includes(b.type));

/** What a motion strip films (view=motion): one block for each thing that moves. */
const MOTION = ["checklist", "counter", "bar_chart", "line_chart", "donut_chart", "progress", "timer", "toggles", "tabs", "rating"];
const STATES: Sample[] = [
  { type: "checklist", fields: { title: "Invoices", items: [], status: { state: "loading", message: "Checking the ledger…" } } },
  rich("weather", { title: "Weather", status: { state: "error", message: "The weather site didn't answer." } }),
  { type: "checklist", fields: { title: "Packing", items: [] } },
  { type: "bar_chart", fields: { title: "Spending", bars: [] } },
  { type: "checklist", fields: { title: "Broken", items: "oops" } },
  { type: "hologram", fields: {} },
];

function Grid({ blocks }: { blocks: Sample[] }) {
  return (
    <div className="g-panel">
      <div className="g-grid">
        {blocks.map((b, i) => (
          <div key={i} data-type={b.type} className={`g-cell g-${b.size ?? sizeOf(b.type)}`}>
            <Live type={b.type} variant="app" initial={b.fields} />
          </div>
        ))}
      </div>
    </div>
  );
}

/** The pinned window's own markup (HudView, app/dashboard/view.tsx), three blocks to a sheet. */
function Sheets({ blocks }: { blocks: Sample[] }) {
  const sheets = Array.from({ length: Math.ceil(blocks.length / 3) }, (_, i) => blocks.slice(i * 3, i * 3 + 3));
  return (
    <div className="g-desk">
      {sheets.map((sheet, i) => (
        <div key={i} className="g-window">
          <div className="dash-hud">
            {sheet.map((b, j) => (
              <div key={j} className="dash-hud-item">
                <Live type={b.type} variant="hud" initial={b.fields} />
              </div>
            ))}
          </div>
        </div>
      ))}
    </div>
  );
}

function Gallery() {
  const show = (v: string) => view === null || view === v;
  return (
    <main className="g">
      {show("home") && (
        <section>
          <h2>A dashboard</h2>
          <Grid blocks={HOME_BLOCKS.map((t) => rich(t))} />
        </section>
      )}
      {view === "motion" && (
        <section>
          <h2>What moves</h2>
          <Grid blocks={MOTION.map((t) => rich(t))} />
        </section>
      )}
      {show("states") && (
        <section>
          <h2>States</h2>
          <Grid blocks={STATES} />
          <Sheets blocks={STATES} />
        </section>
      )}
      {(view === null || view === "blocks" || view === "pinned") &&
        CATEGORIES.map((cat) => {
          const inCat = BLOCKS.filter((b) => b.category === cat && (!only || only.includes(b.type) || only.includes(cat))).map((b) => rich(b.type));
          if (!inCat.length) return null;
          return (
            <section key={cat}>
              <h2>{cat}</h2>
              {view !== "pinned" && <Grid blocks={inCat} />}
              {view !== "blocks" && <Sheets blocks={inCat} />}
            </section>
          );
        })}
      {view === "mixed" && (
        <section>
          <h2>Two directions in one table</h2>
          <Grid blocks={mixedSamples()} />
          <Sheets blocks={mixedSamples()} />
        </section>
      )}
      {view === "dates" && (
        <section>
          <h2>Dates in any script</h2>
          <Grid blocks={dateSamples()} />
        </section>
      )}
      {show("stress") && (
        <section>
          <h2>Hard cases</h2>
          <Grid blocks={HARD} />
          <Sheets blocks={HARD} />
        </section>
      )}
    </main>
  );
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <Gallery />
  </StrictMode>,
);
