// vb-bl-cardbidi-L1 (d233): right-to-left letters pull the numbers and punctuation beside them over to
// their other side, so a card could read differently from what is sent. Each quoted value, and each run
// of right-to-left words outside quotes, is its own isolate (<bdi>); the line around it, on a
// left-to-right element, stays in the order it was written.
import type { ReactNode } from "react";

// The right-to-left blocks: Hebrew to Arabic Extended-A, the presentation forms, and those past U+FFFF.
const RTL = "[\\u0590-\\u08FF\\uFB1D-\\uFDFF\\uFE70-\\uFEFC\\u{10800}-\\u{10FFF}\\u{1E800}-\\u{1EFFF}]";
const HAS_RTL = new RegExp(RTL, "u");
// A JSON-quoted value (its inside), else a run of right-to-left words.
const PARTS = new RegExp(`"((?:\\\\.|[^"\\\\\\n])*)"|${RTL}+(?:[ \\u00a0]+${RTL}+)*`, "gu");

// A translated line with a changing part in it: ask t() for the line with HOLE as that part.
export const HOLE = "\u0000";
export function Framed({ line, what }: { line: string; what: string }) {
  const [from, to = ""] = line.split(HOLE);
  return (
    <>
      {from}
      <bdi dir="ltr">
        <Isolated text={what} />
      </bdi>
      {to}
    </>
  );
}

export function Isolated({ text }: { text: string }) {
  if (!HAS_RTL.test(text)) return <>{text}</>;
  const out: ReactNode[] = [];
  let done = 0;
  for (const m of text.matchAll(PARTS)) {
    const quoted = m[1] !== undefined;
    const part = quoted ? m[1] : m[0];
    if (!HAS_RTL.test(part)) continue;
    const from = m.index + (quoted ? 1 : 0);
    out.push(text.slice(done, from), <bdi key={from}>{part}</bdi>);
    done = from + part.length;
  }
  out.push(text.slice(done));
  return <>{out}</>;
}
