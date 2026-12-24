# Tellwright meeting names (browser extension)

Reads who is in a Google Meet or Zoom web call, who is speaking, and the live captions, and posts them to Tellwright on this PC, so
the meeting transcript has everyone's real name. It sends nothing anywhere else, takes no audio and no screenshots.

## Install it (Load unpacked)

1. In Tellwright, open **Meetings**, then **Settings**, and turn on **Browser extension**. Keep it open: you'll need the
   **port** and the **pairing code**.
2. The installed app carries the extension: the same Settings section shows its folder, with **Show folder**. From the
   source tree instead, run `npm run build:ext` in `app/ui`: the extension is in `app/ui/ext-meet/dist`, and zipped as
   `app/ui/ext-meet/whisper-meeting-names.zip`.
3. In Chrome (or BrowserOS), go to `chrome://extensions`, and turn on **Developer mode** (top right).
4. Click **Load unpacked** and pick the folder Tellwright shows (from source: `dist`, or the unzipped zip).
5. The pairing page opens by itself. Paste the port and the pairing code from Tellwright, then click **Save and test**.
   "Paired" means you're done. To open the page again, click the extension's icon (pin it from the puzzle-piece menu).
6. In each call, turn captions on. In Zoom, open **Participants** once per call.

A red **!** on the icon means it isn't paired, or Tellwright refused the code (on **Save and test** or on a real event): click
it and paste the code again.

## Wire format (source of truth)

The core's listener and `whisper-ai` mirror this (`ReaderEvent` in `app/core/src/ipc/meeting.rs`, `ReaderEventAi`).

`POST http://127.0.0.1:<port>/events`, headers `Content-Type: application/json` and `X-Whisper-Token: <pairing code>`,
one event per request:

```json
{ "t_ms": 1764400000000, "platform": "meet", "tab": 812, "kind": { "type": "Speaking", "name": "Ada Lovelace" } }
```

- `t_ms`: Unix milliseconds when the page showed it. `platform`: `"meet"` or `"zoom"`.
- `tab`: the browser tab the event came from (one tab is one call), added by the service worker. Absent only for the
  pairing test. Events from one tab arrive in the order the page saw them.
- `kind`, tagged by `type`:
  - `Participants { names: string[] }`: everyone in the call, sorted. Sent on joining, whenever someone joins or leaves,
    and again every 15 s (meeting notes are often started after joining). Role labels such as "(Host)", "(You)",
    "(Host, me)" are removed. Never sent empty (a closed panel isn't everyone leaving).
  - `Speaking { name }`: sent when the speaker changes; not repeated while the same person talks, across short pauses, or
    with the heartbeat. A speaking span ends at the next `Speaking` or a `lost` Status, never at an `ok` heartbeat.
  - `Caption { name, text }`: a finished caption line, sent once it stops changing for 1.5 s, or as soon as the next line
    starts. A line that keeps growing is sent in parts: each `text` holds only the words not sent before. If the page reuses
    a line for another speaker or for new words, the old words are sent first and the new ones in full. Meet names the user
    `"You"`. Zoom captions carry no name: it comes from matching the caption's avatar to the participants list, and is `""`
    when no match is known, or when two people share that avatar.
  - `Status { readers: "ok" | "lost", reason }`: only from a tab that is in a call. Sent on joining, on every change, and
    every 15 s as a heartbeat.
    - `ok`: `reason` lists what is readable: `participants`, `captions` (comma separated), or `speaking`.
    - `lost` with `no-match`: in a call, but nothing matched for 10 s (the page changed). Names come from voices.
    - `lost` with `not-in-call`: sent exactly once, when the user leaves the call; then the tab is silent. A tab that was
      never in a call (Meet's home page, the lobby) sends nothing at all.
    - `ok` with `pairing-test`: the options page's **Save and test**. Not part of a meeting.

Replies: `2xx` accepted (unknown kinds and unknown fields are ignored with a `2xx`); `401` bad or missing token. Events
are posted one at a time, in the order the page showed them. Anything else, or no answer within 2 s, drops that event
(nothing is retried), so a listener that hangs never holds up the events behind it.

## How it reads the page

- `src/selectors/meet.ts` and `src/selectors/zoom.ts` hold every selector, one table per platform. Each field is a list tried
  in order; aria, role and data attributes come first, class names last. When Meet or Zoom changes their page, fix it there.
- `src/reader.ts` turns page snapshots into events (diffs, the caption settle, the heartbeat). `src/content.ts` runs it on page
  changes (at most every 250 ms) and on a 1 s timer. `src/background.ts` posts to Tellwright. `src/options.ts` is the pairing page.
- Known gaps, for CR2: Zoom's participants list is virtualised and Meet's video tiles show only some people in big calls,
  so with the list scrolled away or the People panel closed the roster can shrink. `build:ext` writes the zip with
  Windows' `tar.exe` and takes esbuild from vite's install.
- In the installed Zoom app shell the call runs in `iframe#webclient`. The script runs in every frame, and the outer frame stays
  silent.

## Tests

`npm test` in `app/ui` runs these with the app's suite (vitest, jsdom). The fixtures in `test/fixtures/` are built from published
sources, not live calls. **[calls ready] CR2:** replace them with snapshots of a live Meet call and a live Zoom web call, fix the
tables, and check in Chrome that one event reaches a running listener.
