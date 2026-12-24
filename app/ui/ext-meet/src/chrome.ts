// The few extension APIs this extension uses, typed here instead of adding @types/chrome.
interface ChromeApi {
  runtime: {
    sendMessage(message: unknown): Promise<unknown>;
    onMessage: { addListener(fn: (message: unknown, sender: { tab?: { id?: number } }) => void): void };
    onInstalled: { addListener(fn: () => void): void };
    openOptionsPage(): Promise<void>;
  };
  storage: {
    local: {
      get(key: string): Promise<Record<string, unknown>>;
      set(items: Record<string, unknown>): Promise<void>;
    };
    onChanged: { addListener(fn: (changes: Record<string, unknown>, area: string) => void): void };
  };
  action: {
    setBadgeText(details: { text: string }): Promise<void>;
    setBadgeBackgroundColor(details: { color: string }): Promise<void>;
    setTitle(details: { title: string }): Promise<void>;
    onClicked: { addListener(fn: () => void): void };
  };
}

export const ext = (globalThis as unknown as { chrome: ChromeApi }).chrome;

export const PAIRING_KEY = "pairing";

/** The message a content script sends the service worker. */
export interface ReaderMessage {
  kind: "reader-event";
  event: import("./events").ReaderEvent;
}

/** The pairing page's Save and test result, for the toolbar icon. */
export interface PairResultMessage {
  kind: "pair-result";
  result: import("./post").SendResult;
}
