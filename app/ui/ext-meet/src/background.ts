// Service worker: forwards reader events to Tellwright on this PC and shows the pairing state on the
// toolbar icon. Events go nowhere else.
import { ext, PAIRING_KEY, type PairResultMessage, type ReaderMessage } from "./chrome";
import { forwarder } from "./forward";
import { pairingFrom, send, type SendResult } from "./post";

async function pairing() {
  return pairingFrom((await ext.storage.local.get(PAIRING_KEY))[PAIRING_KEY]);
}

const BADGE: Record<SendResult, { text: string; title: string }> = {
  ok: { text: "", title: "Tellwright meeting names: sending names to Tellwright" },
  unpaired: { text: "!", title: "Tellwright meeting names: not paired yet. Click to pair." },
  refused: { text: "!", title: "Tellwright refused the pairing code. Click to paste it again." },
  unreachable: { text: "", title: "Tellwright meeting names: Tellwright isn't running or isn't taking notes" },
};

function show(result: SendResult) {
  void ext.action.setBadgeText({ text: BADGE[result].text });
  void ext.action.setTitle({ title: BADGE[result].title });
}

const forward = forwarder(pairing, send, show);

function isReaderMessage(m: unknown): m is ReaderMessage {
  const msg = m as ReaderMessage | null;
  return msg?.kind === "reader-event" && typeof msg.event?.t_ms === "number" && typeof msg.event.kind?.type === "string";
}

function isPairResult(m: unknown): m is PairResultMessage {
  const msg = m as PairResultMessage | null;
  return msg?.kind === "pair-result" && typeof msg.result === "string" && msg.result in BADGE;
}

ext.runtime.onMessage.addListener((message, sender) => {
  if (isReaderMessage(message)) void forward(message.event, sender.tab?.id);
  // The pairing page's Save and test result, so a refused code keeps the red "!".
  else if (isPairResult(message)) show(message.result);
});

ext.runtime.onInstalled.addListener(() => {
  void ext.action.setBadgeBackgroundColor({ color: "#B4232A" });
  void pairing().then((p) => {
    if (p) return;
    show("unpaired");
    // First run: open the pairing page straight away.
    void ext.runtime.openOptionsPage();
  });
});

ext.action.onClicked.addListener(() => void ext.runtime.openOptionsPage());

// A cleared or broken pairing shows at once; a saved one waits for the test result or real events.
ext.storage.onChanged.addListener((changes, area) => {
  if (area === "local" && PAIRING_KEY in changes) void pairing().then((p) => !p && show("unpaired"));
});
