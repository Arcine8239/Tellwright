# Tellwright design: yellow, ink and paper

The look for 0.4.0: vivid, spacious, little on screen, organised. What the app does, what it says, how safe it is and how it
is reached by keyboard do not change with the look.

`app/ui/src/design/tokens.css` holds the values (colour, type, space, radius, depth, motion); `design/motion.css` and
`motion.ts` hold the movement. No raw colour, size or easing is written anywhere else.

## Six rules

1. **One theme colour: yellow**, everywhere. Banners are flat yellow (`#ffc21a`, light `#ffd45c`, dark `#f5ab00`) with one
   lighter circle and ink text; no gradient crosses colour families. Yellow is never text or a thin line on paper, and never
   carries white text. Focus rings are ink. Small icon tiles keep their own flat colour so places stay easy to find: Home
   yellow with ink, Meetings `#1f46d8`, Dictation `#ec4a1c`, Agent ink with yellow, Settings `#7b776b`, done `#0b7d73`.
2. **Status is words**, with a dot. Danger is red text or a red button.
3. **Two typefaces.** Newsreader for page titles, banner lines, meeting headings, big numbers and the one lead sentence.
   Inter for everything else. Nothing under 13 px; body 15 to 16.
4. **Room.** One centred column (860 px, reading 640), generous space above the title and about 34 px between groups. One
   main button per page: ink with white text (dark: yellow with ink). Grouped rounded lists; no card inside a card, no border around a border, no small label above a title.
5. **A list and its detail are separate pages.** Meetings, then the meeting. No squeezing side by side.
6. **Cut.** Rare controls go behind "More" or into Settings. More than about seven things to press is too many.

## Surfaces and type

| Role | Token | Light | Dark |
|---|---|---|---|
| sheet (the page) | `--w-surface` | `#fffefa` | `#171613` |
| group (lists, cards) | `--w-sunken` | `#f6f3ea` | `#25231d` |
| ink | `--w-ink` | `#16161a` | `#faf7ee` |

The values above are the design's; `tokens.css` states them in `oklch` and wins on the exact number. Speakers and chart
series use the voice colours in `tokens.css`, not the tile colours.

Page title 46 px Newsreader, weight 440, tracking -0.025em; reading view 44; banner line 34; big numbers 52; lead 17.
Inter carries the figures too, with tabular numbers in columns. Geist Mono only where a fixed width matters. Sentence case.
No em dashes.

Radius: 9 controls, 13 rows and menu items, 20 lists and cards, 26 banners and approval cards, full for buttons, the
overlay capsule and avatars. Main button 44 px high, quiet button 38.

## The menu (there is no sidebar)

A glass pill at the top left shows the mark and the page's name. Click or Ctrl+B and the pill grows into the panel: items
land one after another, the page steps back, and a highlighter patch with uneven corners slides to the chosen item before the panel folds away.
Escape, a click outside or choosing closes it. Focus goes into the menu on open and back to the pill on close; closed items
cannot be focused. Anything waiting for you is a count on the pill. Work mode's state stays visible while the menu is
closed. Ctrl+K opens the command bar.

## Motion

- One spring for things that move; a 160 to 200 ms ease for colour and opacity. Leaving is faster than arriving.
- Everything pressable answers: press squashes to 0.96, a row's tile lifts and tilts, ticks draw and strike, switches
  stretch, segments slide, numbers roll, rows arrive in a short stagger (the first eight, first visit only), a new row grows
  in and a deleted one folds away.
- **An animation never delays an action.** Input during one is accepted and redirects it. Typing, inserting dictated text
  and approvals never wait.
- Move with transform and opacity. Width and height change only on the menu pill and the overlay card.
- Nothing loops in the main window except what is live: recording, listening, a running step.
- With reduced motion, or Windows' animation effects off: end states at once, no loops, no confetti.
- It must cost nothing when unseen: a hidden or covered window runs no timers and no animation frames; an idle app stays
  under 1 percent of the processor, measured.

## Pen marks

Drawn once, on the event, then still. None loop except the overlay's nib; reduced motion shows the finished mark.

- A highlighter stroke under the page title; one hand-drawn ring on the one number that needs you.
- Ticking a task writes an ink tick through the box. Saying yes on an approval card writes a signature where the buttons
  were, **only after the core has accepted the approval**; screen readers hear "Approved".
- A button press leaves an ink blot that spreads from the pointer. Empty pages get one line of pen drawing.
- The live line is one solid ink line on yellow, or yellow on ink.

## Glass

Real glass (a blurred backdrop with a lens edge) only inside the main window: the menu and floating bars. The overlay, the
agent and the notepad are their own transparent windows, which cannot blur the desktop, so their cards are a near-solid
frosted fill (94 percent or more) with a bright top edge. Text on glass keeps 4.5:1 over the worst content behind it.

## The dictation overlay

- **Listening:** a small capsule holding only the live line, driven by the real microphone level.
- **First words:** it springs into a card; words arrive from a soft blur, the newest greyer.
- **Writing:** it folds back to the capsule.
- **Ready:** the card opens with the draft and its keys.
- **Inserted:** the card drops towards the text box, **only after the paste is confirmed**. A failed paste never plays this; it
  shows the kept text and what to do.

Every other state (missing facts, comment, learned word, call card, copied, partly typed, needs a click, Esc twice, errors,
fallback) has its own view. A change of size never makes the box jump under the pointer.

## The agent

A living nib: a voice wave for arms over a pen nib. Idle (sways, eyes follow the pointer), listening (the mouth opens with
the mic level), working (writes with its own tip), asking (waves, with a count), finished (one spin and a flourish), stopped
or failed (stands in an ink blot), asleep after two idle minutes. It shows only what the agent is really doing, and its
label says it in words. Click opens quick select, double click opens the current chat, drag moves it and it remembers the
place.

Quick select, top to bottom: the current task (title, live step, Open chat, Stop); up to three recent chats with their
status; Talk, Note, Timer, Meeting. With no task: "Nothing running" and one box to ask in.

**Quick select never approves anything.** "Needs your yes" opens the chat at that exact card. An approval card says what
will happen in words. Talk opens the microphone only from your own click, and shows it.

## Must hold

Every function, string meaning, keyboard path, label and safety card. AA contrast (text 4.5:1, controls and graphics 3:1),
forced colours, reduced motion, right-to-left isolation on cards, 200% zoom, a 720 px wide window. A test that only checks
the old look may change; a test of contrast, access or safety is never loosened.

## Fonts and licences

Newsreader and Inter are both under the SIL Open Font License 1.1, as is Geist Mono. Each font's licence text ships beside
its files in `app/ui/src/assets/fonts` and is named in the app's notices.
