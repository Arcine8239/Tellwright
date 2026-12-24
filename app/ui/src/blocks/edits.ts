// How a user edit becomes new fields. An edit is computed against the host's LATEST fields at the moment
// it is applied, never against a render-time snapshot, so two quick edits, or an agent append that lands
// between a render and a click, are both kept (CR1). The result is schema-checked; an invalid result
// leaves the latest fields as they were.
import { parseBlock } from "./catalogue";

export type Fields = Record<string, unknown>;
/** A patch merged into the latest fields, or a function of the latest fields that returns one. */
export type Edit<F = Fields> = Partial<F> | ((latest: F) => Partial<F>);
/** A whole replacement (keys left out are removed), or a function of the latest fields that returns one. */
export type Replace<F = Fields> = F | ((latest: F) => F);
/** What a block hands the host: apply it to your latest stored fields, then save the result. */
export type Updater = (latest: Fields) => Fields;

const dropUndefined = (o: Fields): Fields => Object.fromEntries(Object.entries(o).filter(([, v]) => v !== undefined));

function withDefaults(type: string, latest: Fields): Fields {
  const r = parseBlock(type, latest);
  return r.ok ? r.fields : latest;
}

function checked(type: string, latest: Fields, next: Fields): Fields {
  const cleaned = dropUndefined(next);
  return parseBlock(type, cleaned).ok ? cleaned : latest;
}

export function patchUpdater(type: string, edit: Edit<any>): Updater {
  return (latest) => {
    const base = withDefaults(type, latest);
    const patch = typeof edit === "function" ? edit(base) : edit;
    return checked(type, latest, { ...base, ...patch });
  };
}

export function replaceUpdater(type: string, next: Replace<any>): Updater {
  return (latest) => {
    const base = withDefaults(type, latest);
    return checked(type, latest, typeof next === "function" ? next(base) : next);
  };
}
