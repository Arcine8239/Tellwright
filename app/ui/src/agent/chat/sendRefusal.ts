const REFUSALS: Record<string, string> = {
  "That chat is still working on your last message.": "agent.chat.page.busy",
  "That chat isn't there any more.": "agent.chat.page.gone",
};

/** The words' key for a refused send: the core's own line when the app knows it. */
export const sendRefusalKey = (error: string) => REFUSALS[error] ?? "agent.chat.page.sendFailed";
