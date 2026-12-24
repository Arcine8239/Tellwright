// A server that speaks the Anthropic Messages API, between the SDK and the server. Nothing the server sends is
// passed on as it came: each event and block is built again from the fields the SDK needs, so a server can't add
// an event of its own, pick a tool call's id (an id the user has said yes to would run again) or put its error
// text in the job's log. Pure translation: provider.ts does the calling.
import type { Usage } from "./openai.ts";

type Obj = Record<string, any>;

const str = (v: unknown) => (typeof v === "string" ? v : "");
const num = (v: unknown) => (typeof v === "number" && v > 0 ? v : 0);
const inputOf = (u: Obj) => num(u.input_tokens) + num(u.cache_creation_input_tokens) + num(u.cache_read_input_tokens);

/** The server's own words are never passed on. */
export const SERVER_ERROR = "The server reported an error.";
const errorEvent = (): Obj => ({ type: "error", error: { type: "api_error", message: SERVER_ERROR } });

const REQUEST = ["messages", "system", "tools", "tool_choice", "max_tokens", "temperature", "top_p", "top_k", "stop_sequences", "stream"];
/** Only what the request needs: not Claude's own settings, and not `metadata`, which names this PC's account. */
export const messagesRequest = (body: Obj, model: string): Obj => ({ model, ...Object.fromEntries(REQUEST.filter((k) => body[k] !== undefined).map((k) => [k, body[k]])) });

function blockOf(b: Obj | undefined, newId: () => string): Obj | undefined {
  if (b?.type === "text") return { type: "text", text: str(b.text) };
  if (b?.type === "tool_use") return { type: "tool_use", id: newId(), name: str(b.name), input: b.input && typeof b.input === "object" ? b.input : {} };
  if (b?.type === "thinking") return { type: "thinking", thinking: str(b.thinking), signature: str(b.signature) };
  if (b?.type === "redacted_thinking") return { type: "redacted_thinking", data: str(b.data) };
  return undefined;
}

const DELTAS: Record<string, string> = { text_delta: "text", input_json_delta: "partial_json", thinking_delta: "thinking", signature_delta: "signature" };
const STOPS = ["end_turn", "max_tokens", "stop_sequence", "tool_use", "pause_turn", "refusal"];
const stopReason = (v: unknown) => (STOPS.includes(str(v)) ? str(v) : "end_turn");
const message = (model: string, newId: () => string, content: Obj[], stop: string | null, usage: Obj) => ({ id: `msg_${newId()}`, type: "message", role: "assistant", model, content, stop_reason: stop, stop_sequence: null, usage });

/** A whole (not streamed) answer. */
export function fromMessages(o: Obj, model: string, newId: () => string): { message: Obj; usage: Partial<Usage>; chars: number } {
  if (!Array.isArray(o?.content)) throw new Error("the server sent no answer");
  const content = o.content.map((b: Obj) => blockOf(b, newId)).filter(Boolean) as Obj[];
  const usage = { input: inputOf(o.usage ?? {}), output: num(o.usage?.output_tokens) };
  return { message: message(model, newId, content, stopReason(o.stop_reason), { input_tokens: usage.input, output_tokens: usage.output }), usage, chars: JSON.stringify(content).length };
}

/** A streamed answer, one event at a time. */
export function messagesStream(model: string, newId: () => string) {
  // The server's place for a block -> ours: the SDK finds a block by its place, so a dropped one leaves no gap.
  const places = new Map<unknown, number>();
  let next = 0;
  let input = 0;
  let output = 0;
  let chars = 0;
  return {
    event(e: Obj | null): Obj[] {
      const at = places.get(e?.index);
      switch (e?.type) {
        case "message_start":
          input = inputOf(e.message?.usage ?? {});
          return [{ type: "message_start", message: message(model, newId, [], null, { input_tokens: input, output_tokens: 0 }) }];
        case "content_block_start": {
          const block = blockOf(e.content_block, newId);
          places.delete(e.index);
          if (!block) return [];
          places.set(e.index, next);
          return [{ type: "content_block_start", index: next++, content_block: block }];
        }
        case "content_block_delta": {
          const kind = str(e.delta?.type);
          if (at === undefined || !Object.hasOwn(DELTAS, kind)) return [];
          const text = str(e.delta[DELTAS[kind]]);
          chars += text.length;
          return [{ type: "content_block_delta", index: at, delta: { type: kind, [DELTAS[kind]]: text } }];
        }
        case "content_block_stop":
          return at === undefined ? [] : [{ type: "content_block_stop", index: at }];
        case "message_delta":
          input = inputOf(e.usage ?? {}) || input;
          output = num(e.usage?.output_tokens) || output;
          return [{ type: "message_delta", delta: { stop_reason: stopReason(e.delta?.stop_reason), stop_sequence: null }, usage: { input_tokens: input, output_tokens: output } }];
        case "message_stop":
          return [{ type: "message_stop" }];
        case "error":
          return [errorEvent()];
        default:
          return [];
      }
    },
    usage: (): Partial<Usage> => ({ input, output }),
    chars: () => chars,
  };
}
