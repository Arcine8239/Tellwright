import type { SelectorTable } from "./table";

// Google Meet (meet.google.com). Sources: TranscripTonic (MIT) for the captions
// region and its structure, Vexa (Apache-2.0) for tiles, names and the speaking classes, vibeconf
// (MIT) for the People panel rows and the "Captions" label. Class names are Meet's generated ones
// and change without notice: they are the last fallback. [calls ready] CR2 re-checks every line
// against a live call snapshot.
export const meet: SelectorTable = {
  platform: "meet",
  inCall: ['button[aria-label*="Leave call" i]', "[data-participant-id]"],
  participant: {
    item: [
      '[role="region"][aria-label="In call" i] [role="listitem"][aria-label]',
      '[role="listitem"][data-participant-id]',
      "[data-participant-id]",
    ],
    name: ["span.notranslate", "@aria-label", "@data-self-name", ".zWGUib", ".XWGOtd"],
  },
  speaking: {
    item: ['[data-audio-level]:not([data-audio-level="0"])', ".Oaajhc", ".HX2H7", ".wEsLMd", ".OgVli"],
    within: "[data-participant-id]",
    name: ["span.notranslate", "@data-self-name", "@aria-label", ".zWGUib", ".XWGOtd"],
  },
  caption: {
    // TranscripTonic's broader `div[role="region"][tabindex="0"]` also matches other panels; add it
    // back only if CR2 shows Meet dropped the label.
    region: ['div[role="region"][aria-label="Captions" i]'],
    // Each block: a header div (avatar img + name span), then the text div. Meet adds non-caption
    // divs at the end of the region; they have no text and are skipped.
    block: [":scope > div"],
    name: ["img + span", "span"],
    text: [":scope > div + div", ".ygicle"],
  },
};
