/* eslint-disable i18next/no-literal-string -- a page for looking at the parts; it never ships. */
import { useState } from "react";
import { createRoot } from "react-dom/client";
import { Banner, Button, Group, Page, Row, Segmented, Switch, Tile, type Area, type TileArea } from "./primitives";
import "../App.css";

const AREAS: Area[] = ["home", "meetings", "dictation", "agent", "settings"];
const TILES: TileArea[] = [...AREAS, "pink", "teal"];

function Demo() {
  const [area, setArea] = useState<Area>("home");
  const [on, setOn] = useState(true);
  return (
    <div data-w-root="" data-area={area} style={{ minHeight: "100vh", background: "var(--w-surface)" }}>
      <div style={{ maxWidth: 860, margin: "0 auto", padding: "64px 24px" }}>
        <Page
          title="Daylight parts"
          lede="Every shared part in one place, in the colour of the area picked."
          actions={<Button>Main button</Button>}
        >
          <Segmented label="Area" value={area} onChange={setArea} options={AREAS.map((value) => ({ value, label: value }))} />
          <Banner title="One thing is waiting for you today." style={{ marginTop: 34 }}>
            <p>A second line, in Inter.</p>
          </Banner>
          <Group title="Buttons and switches" style={{ marginTop: 34 }}>
            <Row title="Buttons" end={<span style={{ display: "inline-flex", gap: 8 }}><Button variant="secondary">Soft</Button><Button variant="ghost">Ghost</Button><Button variant="danger">Delete</Button></span>} />
            <Row title="A switch" sub="Green when on" end={<Switch checked={on} onChange={setOn} label="A switch" />} />
          </Group>
          <Group title="Rows" className="w-enter">
            {TILES.map((tile) => (
              <Row key={tile} tile={<Tile area={tile}>{null}</Tile>} title={tile} sub="What it holds" end="12:30" onClick={() => {}} />
            ))}
          </Group>
        </Page>
      </div>
    </div>
  );
}

const theme = new URLSearchParams(window.location.search).get("theme");
if (theme) document.documentElement.dataset.theme = theme;
createRoot(document.getElementById("root")!).render(<Demo />);
