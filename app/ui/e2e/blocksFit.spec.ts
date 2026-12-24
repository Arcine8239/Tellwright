import { expect, test, type Page } from "@playwright/test";
import { DATE_SENTENCE, DATES } from "../src/blocks/gallery/samples";
import { brokenWords, openAllDetails, openFilledDashboard, showWholePage, tooWide } from "./support/blocksPage";

// What only a real layout can show, measured on the dev-only gallery page (invented data, no backend) with the hard
// samples: nothing is wider than its card, no word breaks that would fit in the card, and bars stand on the zero line.

const WIDTHS = [1040, 720, 420];
const VIEWS = { stress: "view=stress", home: "view=home", every: "view=blocks", states: "view=states" };

async function gallery(page: Page, query: string, width: number) {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.setViewportSize({ width, height: 900 });
  await page.goto(`/src/blocks/gallery/index.html?${query}`);
  await expect(page.locator(".wb").first()).toBeVisible();
  await page.evaluate(() => document.fonts.ready);
  await page.waitForTimeout(400);
}

for (const [name, query] of Object.entries(VIEWS))
  for (const width of WIDTHS)
    test(`blocks fit their cards: ${name} at ${width}`, async ({ page }) => {
      await gallery(page, query, width);
      expect(await tooWide(page)).toEqual([]);
      expect(await brokenWords(page)).toEqual([]);
      // And again with every section open.
      const opened = await openAllDetails(page);
      if (name === "every" || name === "states") expect(opened).toBeGreaterThan(0);
      expect(await tooWide(page)).toEqual([]);
      expect(await brokenWords(page)).toEqual([]);
    });

for (const width of [1040, 720])
  for (const tab of ["Home", "Hard cases"] as const)
    test(`the real Dashboard page fits, top to bottom: ${tab} at ${width}`, async ({ page }) => {
      const errors: string[] = [];
      page.on("pageerror", (e) => errors.push(e.message));
      await page.emulateMedia({ reducedMotion: "reduce" });
      await page.setViewportSize({ width, height: 720 });
      await openFilledDashboard(page, tab);
      await showWholePage(page);
      expect(await tooWide(page)).toEqual([]);
      expect(await brokenWords(page)).toEqual([]);
      expect(errors).toEqual([]);
    });

test("the words in a closed Details are measured once it is open, and don't break", async ({ page }) => {
  await gallery(page, "view=states", 720);
  const details = page.locator(".wb--app .wb-state-details");
  const words = details.locator("li").first();
  // Closed, they are not on the screen: this is why the measure leaves them out.
  expect(await words.evaluate((e) => e.checkVisibility())).toBe(false);
  await details.locator("summary").click();
  await expect(words).toBeVisible();
  await expect(words).toContainText("expected");
  expect(await tooWide(page)).toEqual([]);
  expect(await brokenWords(page)).toEqual([]);
  // Open, it does look at them (it names the first three words of a card).
  await page.addStyleTag({ content: ".wb-state-details li { width: 3ch !important; overflow-wrap: anywhere !important; }" });
  expect((await brokenWords(page)).join()).toMatch(/^checklist: .+ in LI/);
});

test("a long note in the editable table is shown whole", async ({ page }) => {
  await gallery(page, "view=blocks&only=notes_table", 420);
  const cell = page.locator(".wb--app textarea").last();
  await cell.fill("Email the framer about the oak edge, the glass and the old print before Thursday");
  const hidden = await cell.evaluate((e) => [e.scrollWidth - e.clientWidth, e.scrollHeight - e.clientHeight]);
  expect(hidden.every((n) => n <= 1), hidden.join()).toBe(true);
  expect(await tooWide(page)).toEqual([]);
});

/** For each table in a card: does it scroll, and which short cells (dates, times, amounts) take more than one line. */
const tables = (page: Page) =>
  page.evaluate(() =>
    [...document.querySelectorAll<HTMLElement>(".wb--app .wb-table-wrap")].map((box) => {
      const lines = (cell: Element) => {
        const range = document.createRange();
        range.selectNodeContents(cell.querySelector(".wb-cell-size") ?? cell);
        const tops = [...range.getClientRects()].filter((r) => r.width > 0).map((r) => r.top);
        return tops.length ? Math.round((Math.max(...tops) - Math.min(...tops)) / 20) + 1 : 0;
      };
      const field = (cell: Element) => cell.querySelector("textarea");
      return {
        title: box.closest(".wb")!.querySelector("h3, .wb-title")?.textContent ?? "",
        over: box.scrollWidth - box.clientWidth,
        broken: [...box.querySelectorAll(".is-tight, .is-mid")].filter((c) => c.tagName === "TD" && (lines(c) > 1 || (field(c)?.clientHeight ?? 0) > 60)).map((c) => c.textContent),
        wraps: [...box.querySelectorAll("td.is-long")].some((c) => lines(c) > 1),
        stop: box.tabIndex === 0,
      };
    }),
  );

for (const dir of ["ltr", "rtl"])
  for (const width of [1040, 720])
    test(`in a table the long column gives way and dates stay whole: ${dir} at ${width}`, async ({ page }) => {
      await gallery(page, `view=stress&only=table,notes_table&dir=${dir}`, width);
      const all = await tables(page);
      expect(all).toHaveLength(4);
      for (const one of all) expect(one.broken, one.title).toEqual([]);
      // Only the one with nine columns may need to scroll; the others fit because the long column wraps.
      for (const one of all.filter((o) => o.title !== "Wide table")) {
        expect(one.over, one.title).toBeLessThanOrEqual(1);
        expect(one.stop, one.title).toBe(false);
      }
      expect(all.filter((o) => o.wraps).length).toBeGreaterThanOrEqual(3);
      expect(await tooWide(page)).toEqual([]);
      expect(await brokenWords(page)).toEqual([]);
    });

/** The "When" and "Note" cell of each table of view=dates: how many lines they take, and the widths behind it. */
const dateCells = (page: Page) =>
  page.evaluate(() =>
    [...document.querySelectorAll<HTMLElement>(".wb--app .wb-table-wrap")].map((box) => {
      const read = (cell: Element) => {
        const field = cell.querySelector("textarea");
        const range = document.createRange();
        range.selectNodeContents(cell.querySelector(".wb-cell-size") ?? cell);
        const rects = [...range.getClientRects()].filter((r) => r.width > 0);
        const spread = Math.max(...rects.map((r) => r.top)) - Math.min(...rects.map((r) => r.top));
        const copy = Math.round((Math.max(...rects.map((r) => r.right)) - Math.min(...rects.map((r) => r.left))) * 10) / 10;
        if (!field) return { text: cell.textContent!, lines: Math.round(spread / 20) + 1, why: `${copy}px of text` };
        const style = getComputedStyle(field);
        const from = getComputedStyle(cell.querySelector(".wb-cell-size") ?? cell);
        const pad = parseFloat(style.paddingLeft) + parseFloat(style.paddingRight);
        const lines = Math.round((field.clientHeight - parseFloat(style.paddingTop) - parseFloat(style.paddingBottom)) / parseFloat(style.lineHeight));
        const room = field.clientWidth - pad;
        const kept = field.getAttribute("style") ?? "";
        field.style.cssText = "width: max-content; min-width: 0; max-width: none";
        const needs = field.clientWidth - pad;
        field.setAttribute("style", kept);
        const differ = [...style].filter((p) => /^(font|letter|word|text|white|line)/.test(p) && style.getPropertyValue(p) !== from.getPropertyValue(p));
        return { text: field.value, lines, why: `its words need ${needs}px, it has ${room}px, the copy is ${copy}px; differs in ${differ.map((p) => `${p} ${from.getPropertyValue(p)} > ${style.getPropertyValue(p)}`).join(", ")}` };
      };
      const [, when, note] = [...box.querySelectorAll("tbody td")].map(read);
      return { when: when!, note: note! };
    }),
  );

for (const dir of ["ltr", "rtl"])
  for (const width of [1040, 720, 420])
    test(`a date with a time stays on one line in any script, a sentence with one wraps: ${dir} at ${width}`, async ({ page }) => {
      await gallery(page, `view=dates&dir=${dir}`, width);
      const all = await dateCells(page);
      expect(all.map((c) => c.when.text)).toEqual(DATES.flatMap((d) => [d, d]));
      expect(all.filter((c) => c.when.lines > 1).map((c) => `${c.when.text}: ${c.when.why}`)).toEqual([]);
      expect(all.filter((c) => c.note.lines < 2).map((c) => c.note.why)).toEqual([]);
      expect(await tooWide(page)).toEqual([]);
    });

/** Columns whose heading and cells don't share a text edge: neither all their left edges nor all their right ones are
 *  within a pixel. A field's words have no box of their own, so they are measured in a plain copy laid over it. */
const crooked = (page: Page) =>
  page.evaluate(() =>
    [...document.querySelectorAll<HTMLElement>(".wb-table-wrap")].flatMap((box) => {
      const edges = (cell: Element) => {
        const field = cell.querySelector("textarea");
        let from = cell;
        let copy: HTMLElement | undefined;
        if (field) {
          const style = getComputedStyle(field);
          const at = field.getBoundingClientRect();
          copy = document.createElement("div");
          for (const p of style) copy.style.setProperty(p, style.getPropertyValue(p));
          copy.style.cssText += `;position:fixed;margin:0;left:${at.left}px;top:${at.top}px;width:${at.width}px;min-width:0;max-width:none;transition:none`;
          copy.textContent = field.value;
          document.body.append(copy);
          from = copy;
        }
        const range = document.createRange();
        range.selectNodeContents(from);
        let rects = [...range.getClientRects()];
        if (copy) {
          // Word by word: the space a field's line breaks at keeps its width and hangs past the edge, unseen.
          rects = [...copy.textContent!.matchAll(/\S+/g)].flatMap((word) => {
            range.setStart(copy!.firstChild!, word.index);
            range.setEnd(copy!.firstChild!, word.index + word[0].length);
            return [...range.getClientRects()];
          });
          copy.remove();
        }
        rects = rects.filter((r) => r.width > 0);
        return rects.length ? { left: Math.min(...rects.map((r) => r.left)), right: Math.max(...rects.map((r) => r.right)) } : undefined;
      };
      const rows = [...box.querySelectorAll("tbody tr")];
      return [...box.querySelectorAll("thead th")].flatMap((th, i) => {
        const head = edges(th)!;
        const cells = rows.map((r) => edges(r.children[i]!)).filter((e) => !!e);
        const off = (side: "left" | "right") => Math.max(0, ...cells.map((c) => Math.abs(c[side] - head[side])));
        const [left, right] = [off("left"), off("right")];
        return Math.min(left, right) <= 1 ? [] : [`${box.closest(".wb")!.className.includes("wb--hud") ? "pinned " : ""}${th.textContent}: left edges ${left.toFixed(1)}px apart, right ${right.toFixed(1)}px`];
      });
    }),
  );

for (const dir of ["ltr", "rtl"])
  for (const width of [1040, 720])
    test(`a heading stands over its cells, whatever way their text runs: ${dir} at ${width}`, async ({ page }) => {
      for (const query of ["view=mixed", "view=stress&only=table,notes_table", "view=blocks&only=tables"]) {
        await gallery(page, `${query}&dir=${dir}`, width);
        expect(await page.locator(".wb-table th").count()).toBeGreaterThan(5);
        expect(await crooked(page), query).toEqual([]);
      }
    });

test("the heading measure sees one cell 2px out of line, in a field and in plain text", async ({ page }) => {
  await gallery(page, "view=mixed", 1040);
  expect(await crooked(page)).toEqual([]);
  for (const cell of [".wb-table td .wb-cell", ".wb-table td:first-child:not(:has(.wb-cell))"]) {
    const one = page.locator(cell).first();
    await one.evaluate((el: HTMLElement) => (el.style.transform = "translateX(2px)"));
    // Polled: with reduced motion every change still takes a millisecond, and the first read sees the start of it.
    await expect.poll(() => crooked(page), cell).toHaveLength(1);
    await one.evaluate((el: HTMLElement) => (el.style.transform = ""));
  }
});

test("a long text typed over a date wraps inside the card", async ({ page }) => {
  await gallery(page, "view=dates", 420);
  const field = page.getByRole("textbox", { name: "When 1" }).first();
  await field.fill(DATE_SENTENCE);
  const at = await field.evaluate((e) => ({ tall: e.clientHeight, wide: e.clientWidth, card: e.closest(".wb")!.clientWidth, hidden: e.scrollWidth - e.clientWidth }));
  expect(at.tall).toBeGreaterThan(60);
  expect(at.wide).toBeLessThan(at.card);
  expect(at.hidden).toBeLessThanOrEqual(1);
});

for (const dir of ["ltr", "rtl"])
  test(`a table that must scroll fades towards the rest, until the end: ${dir}`, async ({ page }) => {
    await gallery(page, `view=stress&only=table&dir=${dir}`, 420);
    const box = page.locator(".wb--app").getByRole("region", { name: "Wide table" });
    const fades = () =>
      box.evaluate((e) => {
        const s = getComputedStyle(e);
        return { mask: s.maskImage !== "none", left: parseFloat(s.getPropertyValue("--wb-fade-left")), right: parseFloat(s.getPropertyValue("--wb-fade-right")) };
      });
    const [more, start, key] = dir === "rtl" ? (["left", "right", "ArrowLeft"] as const) : (["right", "left", "ArrowRight"] as const);
    expect(await fades()).toMatchObject({ mask: true, [more]: 56, [start]: 0 });
    // By keyboard alone: the box is a stop, the fade stays while it has focus, and the arrows reach the end.
    await box.focus();
    await expect(box).toBeFocused();
    expect(await fades()).toMatchObject({ mask: true, [more]: 56 });
    for (let i = 0; i < 60; i++) await page.keyboard.press(key);
    await expect.poll(fades).toMatchObject({ [more]: 0, [start]: 56 });
  });

test("the two measures see a row that runs past its card and a word cut in half", async ({ page }) => {
  await gallery(page, "view=home", 1040);
  await page.addStyleTag({ content: ".wb-checklist { width: calc(100% + 40px) !important; } .wb-progress-head span { width: 3ch !important; flex: none !important; overflow-wrap: anywhere !important; white-space: normal !important; }" });
  expect((await tooWide(page)).join()).toContain("checklist");
  expect((await brokenWords(page)).join()).toContain("progress");
});

type Bar = { value: number; from: number; to: number; zero: number; label: number[]; cap: string };
const bars = (page: Page, title: string) =>
  page.locator(".wb--app", { hasText: title }).evaluate((card): Bar[] =>
    [...card.querySelectorAll<HTMLElement>(".wb-vbar")].map((b) => {
      const track = b.querySelector<HTMLElement>(".wb-vbar-track")!;
      const t = track.getBoundingClientRect();
      const fill = track.firstElementChild!;
      const f = fill.getBoundingClientRect();
      const l = b.querySelector(".wb-vbar-value")!.getBoundingClientRect();
      const s = getComputedStyle(fill);
      return {
        value: Number(b.title.replace(/^.*: /, "").replace(/−/g, "-").replace(/[^\d.-]/g, "")),
        from: f.top,
        to: f.bottom,
        zero: t.bottom - (t.height * (parseFloat(track.style.getPropertyValue("--wb-zero")) || 0)) / 100,
        label: [l.top, l.bottom],
        cap: `${parseFloat(s.borderTopWidth)} ${parseFloat(s.borderBottomWidth)}`,
      };
    }),
  );

for (const [title, count] of [["Profit by month", 5], ["All below zero", 3], ["All zero", 3]] as const)
  test(`bars stand on the zero line: ${title}`, async ({ page }) => {
    await gallery(page, "view=stress", 1040);
    const all = await bars(page, title);
    expect(all).toHaveLength(count);
    for (const b of all) {
      if (b.value < 0) {
        expect(Math.abs(b.from - b.zero), `${b.value} hangs from zero`).toBeLessThan(1.5);
        expect(b.label[0], `${b.value} has its label under it`).toBeGreaterThanOrEqual(b.to - 1);
        expect(b.cap).toBe("0 4");
      } else {
        expect(Math.abs(b.to - b.zero), `${b.value} stands on zero`).toBeLessThan(1.5);
        expect(b.label[1], `${b.value} has its label over it`).toBeLessThanOrEqual(b.from + 1);
        expect(b.cap).toBe("4 0");
      }
    }
    // As long as the value says, all on one scale.
    const scale = all.filter((b) => Math.abs(b.value) > 100).map((b) => (b.to - b.from) / Math.abs(b.value));
    for (const s of scale) expect(Math.abs(s - scale[0]!) / scale[0]!).toBeLessThan(0.05);
  });

test("a line and a sparkline end where their last value is", async ({ page }) => {
  await gallery(page, "view=stress", 1040);
  const gaps = await page.evaluate(() =>
    [...document.querySelectorAll(".wb--app :is(.wb-plot-area, .wb-spark)")].flatMap((plot) => {
      const lines = [...plot.querySelectorAll<SVGPathElement>(".wb-line")];
      const dots = [...plot.querySelectorAll(".wb-end")].map((d) => d.getBoundingClientRect());
      return lines.map((path) => {
        const p = path.getPointAtLength(path.getTotalLength()).matrixTransform(path.getScreenCTM()!);
        return Math.min(...dots.map((d) => Math.hypot(d.x + d.width / 2 - p.x, d.y + d.height / 2 - p.y)));
      });
    }),
  );
  expect(gaps.length).toBeGreaterThan(5);
  for (const g of gaps) expect(g).toBeLessThan(2);
});
