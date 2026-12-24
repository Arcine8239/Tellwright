// The meetings part of the shared rich sample set (look review 1, item 13): twelve meetings, a long
// summary, three voices, eight tasks. Made up; nothing here is from a real meeting.
import type { MockState } from "./meetingsMock";

const TITLES = [
  "Launch readiness",
  "Pricing page review",
  "Weekly platform sync",
  "Hiring panel debrief",
  "Design critique",
  "Customer call: Northwind",
  "Budget review",
  "Support rota",
  "Roadmap for spring",
  "Incident follow-up",
  "One to one",
  "Partner onboarding",
];

const PEOPLE = [
  { label: "S1", name: "Priya Raman", source: "page" },
  { label: "S2", name: "Jordan Lee", source: "page" },
  { label: "mic", name: "Sam", source: "user" },
];

/** Who each meeting was with: one, a few, many, and nobody the list can name. */
const WITH = [["Priya Raman", "Jordan Lee"], ["Alex"], ["Alex", "Jordan", "Mei"], [], ["Sam", "Mei", "Priya Raman", "Tom"], ["Marta"]];

const SUMMARY = `## Overview

The launch moves to March 3rd so the payment retry can be fixed and tested first. Support gets the new help page a week before.

## Decisions

- Launch on March 3rd
- Keep the old checkout behind a switch for one week
- No discount code at launch

## Payments

- The retry fires twice when the bank answers slowly, so a few customers saw two pending charges.
- Priya traced it to the timeout being shorter than the bank's slowest answer.

## Tasks

- Priya: fix the double retry (Thursday)
- Jordan: write the help page (next Monday)
- Sam: tell support about the new date (today)
- Priya: add a test for a slow bank answer
- Jordan: check the pricing table on a phone
- Sam: draft the launch note (Friday)
- Alex: confirm the rollback switch (owner unsure)
- Sam: book the follow-up for March 5th`;

export const minutes = (m: number) => m * 60_000;

export function richMeetings(): MockState {
  const meetings = TITLES.map((title, i) => {
    const start = new Date(Date.now() - Math.floor(i / 3) * 86_400_000 - minutes(60 + (i % 3) * 110));
    const length = minutes(18 + ((i * 13) % 44));
    const people = WITH[i % WITH.length]!;
    return { id: 100 - i, started_at: start.toISOString(), ended_at: new Date(start.getTime() + length).toISOString(), platform: i % 4 === 3 ? "zoom" : "meet", title, status: "ready", people };
  });
  const length = Date.parse(meetings[0]!.ended_at) - Date.parse(meetings[0]!.started_at);
  const segments = Array.from({ length: 36 }, (_, k) => ({
    label: PEOPLE[(k + Math.floor(k / 4)) % 3]!.label,
    start_ms: Math.floor((k / 36) * length),
    end_ms: Math.floor(((k + 0.4 + (k % 3) * 0.2) / 36) * length),
    text: ["Let's start with the launch date.", "The retry fires twice when the bank is slow.", "I can have the help page ready by Monday.", "Then we move it to March 3rd."][k % 4],
  }));
  return {
    meetings,
    details: {
      [meetings[0]!.id]: { speakers: PEOPLE, segments, flags: [Math.floor(length * 0.22), Math.floor(length * 0.71)], notes: "launch date\nretry bug", summary: SUMMARY, audio_kept_until: null },
    },
  };
}
