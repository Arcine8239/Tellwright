import { expect, test } from "@playwright/test";
import { goSection } from "./support/menu";
import { mockTauri } from "./support/tauri";

// t10 W7: Dictation › Your words, as the user sees it, in light and dark (the Design Lead reviews
// these captures). The core's words_* commands are mocked; nothing real runs.

const word = (over: Record<string, unknown>) => ({
  id: 1,
  text: "Oriven",
  heard: [],
  pending: [],
  off: [],
  kind: "replacement",
  source: "manual",
  state: "active",
  pinned: false,
  hits: 0,
  created: "2026-11-28T10:00:00Z",
  last_used: null,
  ...over,
});

const WORDS = [
  word({ id: 1, text: "Oriven", heard: ["Orivan", "Arriven", "O rivin"], pending: ["O rivin"], source: "draft", hits: 14, last_used: "2026-11-30T09:00:00Z" }),
  word({ id: 2, text: "Tauri", heard: ["Tori", "Torai"], pinned: true, hits: 6, last_used: "2026-11-29T15:00:00Z" }),
  word({ id: 3, text: "sherpa-onnx", heard: ["sherpa on x"], source: "import", last_used: "2026-11-21T11:00:00Z" }),
  word({ id: 4, text: "Whisper Flow", heard: ["wisper flow"], hits: 2, last_used: "2026-11-30T08:10:00Z" }),
  word({ id: 5, text: "Gemma", heard: ["Jemma"], state: "suggested", source: "draft" }),
  word({ id: 6, text: "okay", state: "removed", source: "draft" }),
];

for (const scheme of ["light", "dark"] as const) {
  test(`Your words, ${scheme}`, async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 820 });
    await page.emulateMedia({ colorScheme: scheme });
    await mockTauri(page, {
      words_list: WORDS,
      words_learning_get: { from_drafts: true, after_paste: null },
    });
    await page.goto("/");
    await goSection(page, "Dictation");
    await page.getByRole("button", { name: "Your words" }).click();
    await expect(page.getByRole("heading", { level: 1 })).toHaveText("Your words");
    await expect(page.getByRole("table", { name: "Your words" })).toContainText("Oriven");
    await page.screenshot({ path: `test-results/words-${scheme}.png`, fullPage: true });
    await page.getByRole("radio", { name: "To review" }).click();
    await expect(page.getByRole("table", { name: "Your words" })).toContainText("Gemma");
    await page.screenshot({ path: `test-results/words-review-${scheme}.png`, fullPage: true });
  });
}

// t10-5: Keep all on a suggested word keeps the word and its waiting heard forms in one tap.
test("Keep all keeps a suggested word with every waiting heard form", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 820 });
  const wispr = word({ id: 7, text: "Wispr", heard: ["whisper", "wisp her", "whispa"], pending: ["whisper", "wisp her", "whispa"], state: "suggested", source: "draft" });
  await mockTauri(page, {
    words_list: [...WORDS, wispr],
    words_learning_get: { from_drafts: true, after_paste: null },
    words_keep_all: { ...wispr, state: "active", heard: ["whisper", "wisp her", "whispa"], pending: [] },
  });
  await page.goto("/");
  await goSection(page, "Dictation");
  await page.getByRole("button", { name: "Your words" }).click();
  await page.getByRole("radio", { name: "To review" }).click();
  // W-d: it reads "Keep all"; the forms it keeps are its accessible name and tooltip.
  const all = page.getByRole("button", { name: "Keep all: Wispr and 3 heard forms" });
  await expect(all).toBeVisible();
  await expect(all).toHaveText("Keep all");
  await expect(all).toHaveAttribute("title", "Keep Wispr + whisper, wisp her, whispa");
  await expect(page.getByRole("radio", { name: "To review" })).toHaveAttribute("aria-checked", "true");
  await expect(page.getByRole("radio", { name: "In use" })).toHaveAttribute("aria-checked", "false");
  // The selected pill fades over --w-dur-quick: capture after it has settled (VC L2's capture).
  await page.waitForTimeout(400);
  await page.screenshot({ path: "test-results/words-keepall.png", fullPage: true });
  await all.click();
  await expect
    .poll(() =>
      page.evaluate(() =>
        (window as unknown as { __mock: { calls: { cmd: string; args: unknown }[] } }).__mock.calls
          .filter((c) => c.cmd === "words_keep_all" || c.cmd === "words_keep")
          .map((c) => [c.cmd, c.args]),
      ),
    )
    .toEqual([["words_keep_all", { id: 7 }]]);
  await expect(page.getByRole("table", { name: "Your words" })).not.toContainText("Wispr");
});

// A waiting form is drawn once, as waiting; in To review it has its own Keep (check) and Drop (×).
test("a waiting form shows once, with Keep and Drop under To review", async ({ page }) => {
  await mockTauri(page, { words_list: WORDS, words_learning_get: { from_drafts: true, after_paste: null } });
  await page.goto("/");
  await goSection(page, "Dictation");
  await page.getByRole("button", { name: "Your words" }).click();
  const row = page.getByRole("row").filter({ hasText: "Oriven" });
  // The chip says the form, then a hidden "waiting" note for a screen reader (a212984d), so its text no
  // longer equals the form alone: match from the start of the text.
  await expect(row.getByText(/^O rivin/)).toHaveCount(1);
  await page.getByRole("radio", { name: "To review" }).click();
  await expect(row.getByRole("button", { name: "Keep “O rivin” for Oriven" })).toBeVisible();
  await expect(row.getByRole("button", { name: "Drop “O rivin” from Oriven" })).toBeVisible();
});

// W-b (live test of #9): the words list never scrolls sideways at any window width from 720 px up;
// every action stays inside the card.
for (const width of [720, 1040, 1280]) {
  test(`no sideways scroll at ${width} px, and every action is inside the card`, async ({ page }) => {
    await page.setViewportSize({ width, height: 720 });
    const wispr = word({ id: 7, text: "Wispr", heard: ["whisper", "wisp her", "whispa"], pending: ["whisper", "wisp her", "whispa"], state: "suggested", source: "draft" });
    await mockTauri(page, { words_list: [...WORDS, wispr], words_learning_get: { from_drafts: true, after_paste: null } });
    await page.goto("/");
    await goSection(page, "Dictation");
    await page.getByRole("button", { name: "Your words" }).click();
    for (const view of ["In use", "To review"]) {
      await page.getByRole("radio", { name: new RegExp(`^${view}`) }).click();
      const fits = await page.evaluate(() => {
        const card = document.querySelector(".ds-words-card") as HTMLElement;
        const wrap = card.querySelector(".ds-table-wrap") as HTMLElement | null;
        const box = card.getBoundingClientRect();
        const out = Array.from(card.querySelectorAll("button")).filter((b) => {
          const r = b.getBoundingClientRect();
          return r.width > 0 && (r.right > box.right + 0.5 || r.left < box.left - 0.5);
        });
        return { scrolls: wrap ? wrap.scrollWidth > wrap.clientWidth + 1 : false, outside: out.map((b) => b.getAttribute("aria-label") ?? b.textContent) };
      });
      expect(fits, view).toEqual({ scrolls: false, outside: [] });
    }
  });
}

// VC L2: stacked (720 px), the outlined Keep and Keep all pills line up with the word above them;
// only a ghost icon (no outline) is pulled back, so its glyph sits on the text column.
test("stacked at 720 px, the outlined pills line up with the text column", async ({ page }) => {
  await page.setViewportSize({ width: 720, height: 720 });
  const wispr = word({ id: 7, text: "Wispr", heard: ["whisper", "wisp her", "whispa"], pending: ["whisper", "wisp her", "whispa"], state: "suggested", source: "draft" });
  await mockTauri(page, { words_list: [...WORDS, wispr], words_learning_get: { from_drafts: true, after_paste: null } });
  await page.goto("/");
  await goSection(page, "Dictation");
  await page.getByRole("button", { name: "Your words" }).click();
  await page.getByRole("radio", { name: /^To review/ }).click();
  const offsets = await page.evaluate(() =>
    Array.from(document.querySelectorAll(".ds-words tbody tr")).map((tr) => {
      const text = (tr.querySelector("[data-testid=word-text]") as HTMLElement).getBoundingClientRect().left;
      const pill = tr.querySelector(".ds-words__actions .w-btn--secondary") as HTMLElement | null;
      return { word: tr.querySelector("[data-testid=word-text]")!.textContent, off: pill ? Math.round(pill.getBoundingClientRect().left - text) : null };
    }),
  );
  const pills = offsets.filter((o) => o.off !== null);
  expect(pills.length).toBeGreaterThanOrEqual(2);
  for (const p of pills) expect(p, p.word ?? "").toEqual({ word: p.word, off: 0 });
});
