import type { SelectorTable } from "./table";

// Zoom web client (app.zoom.us/wc/*). Sources: vibeconf (MIT) for the
// participants list, Vexa (Apache-2.0) for the active-speaker frame and footer name, TranscripTonic
// (MIT) for the captions box. Zoom's captions carry no name, only the speaker's avatar, so they are
// named by matching it against the participants list (open it once per call). Zoom's markup is
// written from published sources, not a live snapshot: [calls ready] CR2 replaces the fixtures.
export const zoom: SelectorTable = {
  platform: "zoom",
  // The installed-app shell hosts the call in iframe#webclient; the script in that frame reports.
  deferTo: ["iframe#webclient"],
  inCall: ["#wc-footer", 'button[aria-label="Leave" i]', "#participants-ul", ".speaker-active-container__video-frame"],
  participant: {
    item: ['#participants-ul [role="rowgroup"] .participants-li', "#participants-ul .participants-li", ".participants-li"],
    name: [".participants-item__display-name"],
    avatar: ["img.participants-item__avatar"],
  },
  speaking: {
    item: [
      ".participants-li .participants-icon__voip-speaking-icon",
      ".speaker-active-container__video-frame",
      ".speaker-bar-container__video-frame--active",
      '[class*="single-"][class*="-container__video-frame"]',
    ],
    within: ".participants-li",
    name: [".participants-item__display-name", ".video-avatar__avatar-footer span", ".video-avatar__avatar-footer"],
  },
  caption: {
    region: ["#live-transcription-subtitle", ".live-transcription-subtitle__box"],
    block: [".live-transcription-subtitle__box > div", ".live-transcription-subtitle__item"],
    name: [],
    text: [".live-transcription-subtitle__item", ""],
    avatar: ["img"],
  },
};
