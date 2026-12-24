// Between the Anthropic Messages API, which the Claude Agent SDK speaks, and OpenAI-style chat completions, which
// most other servers speak. Pure translation: provider.ts does the calling. Tool calls go through as the model
// gave them, so the gate judges the same names and inputs; only their ids are ours (see provider.ts).

import { SERVER_ERROR } from "./messages.ts";

export type Usage = { input: number; output: number };
type Obj = Record<string, any>;

const textOf = (content: unknown): string =>
  typeof content === "string" ? content : Array.isArray(content) ? content.filter((b) => b?.type === "text").map((b) => String(b.text ?? "")).join("\n\n") : "";

const imagePart = (b: Obj): Obj => ({
  type: "image_url",
  image_url: { url: b.source?.type === "base64" ? `data:${b.source.media_type};base64,${b.source.data}` : String(b.source?.url ?? "") },
});

function userMessages(blocks: Obj[]): Obj[] {
  const out: Obj[] = [];
  const parts: Obj[] = [];
  // Tool answers must follow the call at once, so they go first; their pictures follow as the user's.
  for (const b of blocks) {
    if (b?.type === "tool_result") {
      const content = textOf(b.content);
      out.push({ role: "tool", tool_call_id: b.tool_use_id, content: b.is_error ? `Error: ${content}` : content });
      if (Array.isArray(b.content)) parts.push(...b.content.filter((c: Obj) => c?.type === "image").map(imagePart));
    } else if (b?.type === "text") parts.push({ type: "text", text: String(b.text ?? "") });
    else if (b?.type === "image") parts.push(imagePart(b));
  }
  if (parts.length) out.push({ role: "user", content: parts.every((p) => p.type === "text") ? parts.map((p) => p.text).join("\n\n") : parts });
  return out;
}

function assistantMessage(blocks: Obj[]): Obj | undefined {
  const content = textOf(blocks);
  const calls = blocks
    .filter((b) => b?.type === "tool_use")
    .map((b) => ({ id: b.id, type: "function", function: { name: b.name, arguments: JSON.stringify(b.input ?? {}) } }));
  if (!content && !calls.length) return undefined;
  return { role: "assistant", content: content || null, ...(calls.length ? { tool_calls: calls } : {}) };
}

/** A Messages request as a chat completions request for `model`. */
export function toChat(body: Obj, model: string): Obj {
  const system = textOf(body.system);
  const messages: Obj[] = system ? [{ role: "system", content: system }] : [];
  for (const m of body.messages ?? []) {
    if (typeof m.content === "string") messages.push({ role: m.role, content: m.content });
    else if (m.role === "assistant") {
      const a = assistantMessage(m.content ?? []);
      if (a) messages.push(a);
    } else messages.push(...userMessages(m.content ?? []));
  }
  const tools = (body.tools ?? [])
    .filter((t: Obj) => t?.input_schema)
    .map((t: Obj) => ({ type: "function", function: { name: t.name, description: t.description, parameters: t.input_schema } }));
  const choice = body.tool_choice?.type;
  return {
    model,
    messages,
    ...(tools.length ? { tools } : {}),
    ...(tools.length && choice
      ? { tool_choice: choice === "any" ? "required" : choice === "tool" ? { type: "function", function: { name: body.tool_choice.name } } : choice }
      : {}),
    ...(typeof body.max_tokens === "number" ? { max_tokens: body.max_tokens } : {}),
    ...(body.stop_sequences?.length ? { stop: body.stop_sequences } : {}),
    ...(body.stream ? { stream: true, stream_options: { include_usage: true } } : {}),
  };
}

// Arguments that aren't a JSON object go on under a name no tool takes: never as an empty call, which could
// run a tool with its defaults.
function toolInput(args: string): Obj {
  if (!args.trim()) return {};
  try {
    const v = JSON.parse(args);
    if (v && typeof v === "object" && !Array.isArray(v)) return v;
  } catch {
    // Not JSON.
  }
  return { _invalid_arguments: args.slice(0, 2000) };
}

type Call = { name: string; args: string };
const usable = (calls: Call[], finish: string | undefined) =>
  calls.filter((c) => c.name && (finish !== "length" || !("_invalid_arguments" in toolInput(c.args))));
const stopReason = (calls: number, finish: string | undefined) => (calls ? "tool_use" : finish === "length" ? "max_tokens" : "end_turn");
const reportedUsage = (u: Obj | null | undefined): Usage | undefined =>
  u && typeof u.prompt_tokens === "number" ? { input: u.prompt_tokens, output: Number(u.completion_tokens) || 0 } : undefined;

/** A whole (not streamed) chat answer as a Messages answer. */
export function fromChat(o: Obj, model: string, newId: () => string): { message: Obj; usage?: Usage; chars: number } {
  const choice = o.choices?.[0];
  if (!choice?.message) throw new Error("the server sent no answer");
  const text = textOf(choice.message.content);
  const raw: Call[] = (choice.message.tool_calls ?? []).map((c: Obj) => ({ name: String(c.function?.name ?? ""), args: String(c.function?.arguments ?? "") }));
  const calls = usable(raw, choice.finish_reason);
  const usage = reportedUsage(o.usage);
  const content = [
    ...(text ? [{ type: "text", text }] : []),
    ...calls.map((c) => ({ type: "tool_use", id: newId(), name: c.name, input: toolInput(c.args) })),
  ];
  return {
    message: {
      id: `msg_${newId()}`, type: "message", role: "assistant", model, content,
      stop_reason: stopReason(calls.length, choice.finish_reason), stop_sequence: null,
      usage: { input_tokens: usage?.input ?? 0, output_tokens: usage?.output ?? 0 },
    },
    usage,
    chars: text.length + raw.reduce((a, c) => a + c.args.length, 0),
  };
}

/** A chat stream as a Messages stream. Text goes on as it comes; tool calls once their arguments are whole. */
export function chatStream(model: string, newId: () => string, estimatedInput: number) {
  const calls: Call[] = [];
  let started = false;
  let textOpen = false;
  let index = 0;
  let finish: string | undefined;
  let usage: Usage | undefined;
  let chars = 0;
  const start = (): Obj[] => {
    if (started) return [];
    started = true;
    return [{ type: "message_start", message: { id: `msg_${newId()}`, type: "message", role: "assistant", model, content: [], stop_reason: null, stop_sequence: null, usage: { input_tokens: estimatedInput, output_tokens: 0 } } }];
  };
  const stopText = (): Obj[] => {
    if (!textOpen) return [];
    textOpen = false;
    return [{ type: "content_block_stop", index: index++ }];
  };
  return {
    chunk(o: Obj): Obj[] {
      if (o.error) return [{ type: "error", error: { type: "api_error", message: SERVER_ERROR } }];
      usage = reportedUsage(o.usage) ?? usage;
      const choice = o.choices?.[0];
      if (!choice) return [];
      finish = choice.finish_reason ?? finish;
      const out = start();
      const delta = choice.delta ?? {};
      const text = textOf(delta.content) || (typeof delta.refusal === "string" ? delta.refusal : "");
      if (text) {
        chars += text.length;
        if (!textOpen) out.push({ type: "content_block_start", index, content_block: { type: "text", text: "" } });
        textOpen = true;
        out.push({ type: "content_block_delta", index, delta: { type: "text_delta", text } });
      }
      for (const [i, c] of (delta.tool_calls ?? []).entries()) {
        const at = (calls[c.index ?? i] ??= { name: "", args: "" });
        if (c.function?.name && !at.name) at.name = c.function.name;
        const args = c.function?.arguments;
        const more = typeof args === "string" ? args : args ? JSON.stringify(args) : "";
        at.args += more;
        chars += more.length;
      }
      return out;
    },
    end(): Obj[] {
      if (!started) return [{ type: "error", error: { type: "api_error", message: "The server sent no answer." } }];
      const out = stopText();
      const whole = usable(calls.filter(Boolean), finish);
      for (const c of whole) {
        out.push({ type: "content_block_start", index, content_block: { type: "tool_use", id: newId(), name: c.name, input: {} } });
        out.push({ type: "content_block_delta", index, delta: { type: "input_json_delta", partial_json: JSON.stringify(toolInput(c.args)) } });
        out.push({ type: "content_block_stop", index: index++ });
      }
      out.push({ type: "message_delta", delta: { stop_reason: stopReason(whole.length, finish), stop_sequence: null }, usage: { input_tokens: usage?.input ?? estimatedInput, output_tokens: usage?.output ?? Math.ceil(chars / 4) } });
      out.push({ type: "message_stop" });
      return out;
    },
    usage: () => usage,
    chars: () => chars,
  };
}
