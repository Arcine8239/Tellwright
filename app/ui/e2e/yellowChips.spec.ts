import { expect, test, type Locator, type Page } from "@playwright/test";
import { mockTauri, type Responses } from "./support/tauri";
import { AGENT, ASK, SCRIPT_ASK } from "./support/designFixtures";
import { goSection, menuPill } from "./support/menu";

// In dark theme the ask card's kind chip was dark on
// dark on the yellow card. Every chip, tag and line on a yellow surface reads at 4.5 to 1 or better
// against what is painted under it, in both themes, and every ask says why without a click.
// DESIGN_CAPTURE=1 also writes a picture of each case into DESIGN_OUT.

const OUT = process.env.DESIGN_OUT ?? "test-results/yellow";

/** Text colour against every background painted from the page down to the element. */
const contrast = (el: Locator) =>
  el.evaluate((e) => {
    const c = document.createElement("canvas").getContext("2d", { willReadFrequently: true })!;
    const rgb = () => Array.from(c.getImageData(0, 0, 1, 1).data.slice(0, 3));
    const chain: Element[] = [];
    for (let n: Element | null = e; n; n = n.parentElement) chain.unshift(n);
    for (const n of chain) {
      c.fillStyle = getComputedStyle(n).backgroundColor;
      c.fillRect(0, 0, 1, 1);
    }
    const ground = rgb();
    c.fillStyle = getComputedStyle(e).color;
    c.fillRect(0, 0, 1, 1);
    const ink = rgb();
    const lum = ([r, g, b]: number[]) => {
      const f = (v: number) => ((v /= 255) <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
      return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b);
    };
    const [hi, lo] = [lum(ink), lum(ground)].sort((a, b) => b - a);
    return (hi + 0.05) / (lo + 0.05);
  });

/** A chip has a ground of its own (paper), and reads against it. */
async function paperChip(chip: Locator, what: string) {
  await expect(chip, what).toBeVisible();
  const own = await chip.evaluate((e) => getComputedStyle(e).backgroundColor);
  expect(own, `${what}: no ground of its own`).not.toBe("rgba(0, 0, 0, 0)");
  expect(await contrast(chip), what).toBeGreaterThanOrEqual(4.5);
}
async function reads(el: Locator, what: string) {
  await expect(el, what).toBeVisible();
  expect(await contrast(el), what).toBeGreaterThanOrEqual(4.5);
}

const RISKY = {
  ...ASK,
  stale: true,
  summary: 'Click "Send"\u202E in Gmail',
  element: { role: "button", name: "Send" },
  page: { title: "Gmail", url: "https://mail.google.com/mail/u/0/" },
  risky: true,
};
const SCRIPT = { ...SCRIPT_ASK, id: ASK.id };
const SAVE = {
  ...ASK,
  tool: "save_table",
  summary: "Save table 1 as CSV",
  save: { kind: "csv", path: "C:\\Users\\Sam\\Documents\\laptops.csv", rows: 12, columns: 4, bytes: 1229, guarded_cells: 2, replaces: true, synced: true },
};

async function openJob(page: Page, ask: Record<string, unknown>) {
  const responses: Responses = { ...AGENT, agent_requests_list: [ask] };
  await mockTauri(page, responses);
  await page.goto("/");
  await expect(menuPill(page)).toBeVisible();
  await goSection(page, "Agent");
}
const picture = async (page: Page, name: string) => {
  if (process.env.DESIGN_CAPTURE) await page.screenshot({ path: `${OUT}/${name}.png` });
};

for (const scheme of ["light", "dark"] as const) {
  for (const [width, height] of [
    [720, 600],
    [1040, 720],
  ]) {
    test.describe(`yellow surfaces, ${scheme}, ${width}`, () => {
      test.use({ viewport: { width, height }, colorScheme: scheme });

      test("every chip on the ask card and the job rows reads, and the card says why", async ({ page }) => {
        await openJob(page, RISKY);
        const row = page.getByTestId("job-row-J1");
        await reads(row.locator(".aj-status"), "row status");
        await reads(row.locator(".aj-source"), "row source");
        await picture(page, `rows-${width}-${scheme}`);

        await row.click();
        await reads(page.locator(".aj-detail__head .aj-status"), "job head status");
        const card = page.getByTestId(`request-${ASK.id}`);
        await expect(card).toBeInViewport();
        await paperChip(card.locator(".agent-chip"), "kind");
        await paperChip(card.locator('.agent-tag[data-tone="danger"]'), "risky");
        await paperChip(card.locator('span.agent-tag[data-tone="warning"]'), "stale");
        await paperChip(card.locator('p.agent-tag[data-tone="warning"]'), "hidden characters");
        await reads(card.locator(".agent-target__element[data-risky] strong"), "risky element");
        const why = card.locator(".agent-request__why");
        await expect(why).toHaveText(/^Asks because /);
        await reads(why, "reason");
        await picture(page, `ask-${width}-${scheme}`);
      });

      test("a script's code and reason read on the card", async ({ page }) => {
        await openJob(page, SCRIPT);
        await page.getByTestId("job-row-J1").click();
        const card = page.getByTestId(`request-${ASK.id}`);
        await reads(card.locator(".agent-script"), "script code");
        await expect(card.locator(".agent-request__why")).toHaveText(/^Asks because /);
        await reads(card.locator(".agent-request__why"), "reason");
        await picture(page, `script-${width}-${scheme}`);
      });

      test("a Save card inside the yellow card reads and says why", async ({ page }) => {
        await openJob(page, SAVE);
        await page.getByTestId("job-row-J1").click();
        const save = page.getByTestId(`request-${ASK.id}`).locator(".cs");
        await reads(save.locator(".cs-title"), "title");
        await expect(save.locator(".cs-why")).toHaveText("Asks because it writes a file to this PC.");
        await reads(save.locator(".cs-why"), "reason");
        await reads(save.locator(".cs-path"), "path");
        // Inside its step it draws no box of its own, and its warnings are a yellow tint, not pink.
        await expect(save).toHaveCSS("box-shadow", "none");
        const warns = await save.locator(".cs-warn").all();
        expect(warns).toHaveLength(3);
        for (const [i, warn] of warns.entries()) {
          await reads(warn, `warning ${i}`);
          const [, g, b] = await warn.evaluate((e) => {
            const c = document.createElement("canvas").getContext("2d")!;
            c.fillStyle = getComputedStyle(e).backgroundColor;
            c.fillRect(0, 0, 1, 1);
            return Array.from(c.getImageData(0, 0, 1, 1).data.slice(0, 3));
          });
          expect(g, `warning ${i} is pink`).toBeGreaterThan(b);
        }
        await picture(page, `save-${width}-${scheme}`);
      });
    });
  }
}
