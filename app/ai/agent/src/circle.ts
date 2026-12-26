// Going in circles (B3). Not a step limit: a job takes as many steps as it needs. Only the same call, failing the
// same way three times, isn't run a fourth time.
export const CIRCLE_FAILS = 3;
export const CIRCLE_REFUSAL =
  "Not run: this same call has already failed the same way three times. Change the approach or ask the user. (This is Tellwright's guard, not the user saying no.)";

// An input's keys in one order, so the same input is the same call.
const stable = (v: unknown): string =>
  JSON.stringify(v, (_k, x) => (x && typeof x === "object" && !Array.isArray(x) ? Object.fromEntries(Object.entries(x).sort(([a], [b]) => a.localeCompare(b))) : x)) ?? "";
// Numbers (times, ids) change from try to try without making it another failure.
const way = (error: string) => error.toLowerCase().replace(/\d+/g, "#").replace(/\s+/g, " ").trim().slice(0, 500);

export function circles() {
  const failed = new Map<string, { how: string; times: number }>();
  const key = (tool: string, input: unknown) => `${tool} ${stable(input)}`;
  return {
    // One call's result: no error, it worked.
    note(tool: string, input: unknown, error?: string) {
      const k = key(tool, input);
      if (error === undefined) return void failed.delete(k);
      const how = way(error);
      const seen = failed.get(k);
      failed.set(k, { how, times: seen?.how === how ? seen.times + 1 : 1 });
    },
    refuses: (tool: string, input: unknown) => (failed.get(key(tool, input))?.times ?? 0) >= CIRCLE_FAILS,
    // What the job could not do before may work now (the browser was started again).
    clear: () => failed.clear(),
  };
}
