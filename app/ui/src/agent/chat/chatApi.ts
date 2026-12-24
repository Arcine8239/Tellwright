import { commands, type SaveKind } from "@/bindings";

/**
 * chat-0 (Agent AI): the chat commands, through their generated bindings. A thrown error is a result with
 * its words, never a rejection.
 */
async function call<T>(run: () => Promise<T>): Promise<T | { status: "error"; error: string }> {
  try {
    return await run();
  } catch (e) {
    return { status: "error", error: String(e) };
  }
}

/** Sends the user's message. `thread` null starts a new chat; the core makes one job of it. */
export const chatSend = (thread: string | null, text: string) => call(() => commands.agentChatSend(thread, text));
/** The chats, newest first; deleted ones are not listed. */
export const threadsList = () => call(() => commands.agentThreadsList());
/** One chat with its messages, oldest first. A job's steps and answer come from jobSteps. */
export const threadGet = (thread: string) => call(() => commands.agentThreadGet(thread));
export const threadRename = (thread: string, title: string) => call(() => commands.agentThreadRename(thread, title));
/** Stops every unfinished job of the chat, then hides it; restorable for 30 s. */
export const threadDelete = (thread: string) => call(() => commands.agentThreadDelete(thread));
export const threadUndelete = (thread: string) => call(() => commands.agentThreadUndelete(thread));
/** The answer to a card (a Save card among them): the request and yes or no. */
export const requestDecide = (id: string, allow: boolean) => call(() => commands.agentRequestDecide(id, allow));
/** Opens the native dialog, then the exact approval card. `request` null = the user cancelled the dialog. */
export const saveTable = (job: string, table: number, kind: SaveKind, order?: number[]) =>
  call(() => commands.agentSaveTable(job, table, kind, order ?? null));
