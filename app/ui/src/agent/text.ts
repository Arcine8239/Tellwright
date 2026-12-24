// Characters a web page could plant in an approval summary or detail so it reads differently from
// what will happen: every Unicode default-ignorable code point (direction controls, zero-width and
// filler characters, the BOM, variation selectors, tag characters "ASCII smuggling", Hangul and
// Mongolian fillers, musical and shorthand format controls...), the interlinear annotation characters
// (format controls Unicode doesn't count as ignorable) and every control character but tab,
// line feed and carriage return. Kept only where real text needs them:
// - the three RGI subdivision flags (England, Scotland, Wales) whole; any other tag run, even a
//   valid-looking flag, hides characters and is removed (vf-120, VB residual);
// - ZWNJ/ZWJ between letters of scripts that use them (by Script_Extensions: never Latin, Cyrillic
//   or Greek, where a joiner only makes a lookalike), and ZWJ inside an emoji sequence (vf-121);
// - U+FE0F after an emoji, or after a keycap base only when U+20E3 follows.
// Anything removed is flagged. Written with escapes only: this file must not itself contain the
// characters it removes.
const KEEP = [
  "\u{1F3F4}\u{E0067}\u{E0062}\u{E0065}\u{E006E}\u{E0067}\u{E007F}|\u{1F3F4}\u{E0067}\u{E0062}\u{E0073}\u{E0063}\u{E0074}\u{E007F}|\u{1F3F4}\u{E0067}\u{E0062}\u{E0077}\u{E006C}\u{E0073}\u{E007F}",
  "(?<=[\\p{L}\\p{M}])(?<![\\p{Script_Extensions=Latin}\\p{Script_Extensions=Cyrillic}\\p{Script_Extensions=Greek}])[\u200C\u200D](?=[\\p{L}\\p{M}])(?![\\p{Script_Extensions=Latin}\\p{Script_Extensions=Cyrillic}\\p{Script_Extensions=Greek}])",
  "(?<=[\\p{Extended_Pictographic}\\p{Emoji_Modifier}\uFE0F])\u200D(?=\\p{Extended_Pictographic})",
  "(?<=\\p{Extended_Pictographic})\uFE0F",
  "(?<=[0-9#*])\uFE0F(?=\u20E3)",
].join("|");
const HIDDEN = new RegExp(
  `(${KEEP})|\\p{Default_Ignorable_Code_Point}|[\uFFF9-\uFFFB\u0000-\u0008\u000B\u000C\u000E-\u001F\u007F-\u009F]`,
  "gu",
);
// Line and paragraph separators become a space, so words either side don't run together.
const SEPARATORS = /[\u2028\u2029]/g;

/** An approval summary or detail with hidden characters removed, and whether any were (vf-62, 91, 108, 120-122, VB). */
export function cleanSummary(summary: string): { text: string; hadControls: boolean } {
  const text = summary.replace(SEPARATORS, " ").replace(HIDDEN, (_m, kept: string | undefined) => kept ?? "");
  return { text, hadControls: text !== summary };
}

/**
 * Agent or page text as the Agent UI shows it as plain text (vc-dfp-L3): the same removal as an
 * approval's, so no hidden or direction control can make words read differently from what they are
 * (a right-to-left override turning "moc.knab" into "bank.com" beside its real address).
 */
export function shown(text: string): string {
  return cleanSummary(text).text;
}
