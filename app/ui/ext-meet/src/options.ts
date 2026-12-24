// The options page: the port and pairing code from Whisper's Meetings settings.
import { ext, PAIRING_KEY, type PairResultMessage } from "./chrome";
import { pair } from "./pair";
import { pairingFrom, send } from "./post";

const form = document.getElementById("pairing") as HTMLFormElement;
const port = document.getElementById("port") as HTMLInputElement;
const token = document.getElementById("token") as HTMLInputElement;
const status = document.getElementById("status") as HTMLElement;
const button = form.querySelector("button") as HTMLButtonElement;

void ext.storage.local.get(PAIRING_KEY).then((items) => {
  const saved = pairingFrom(items[PAIRING_KEY]);
  if (saved) {
    port.value = String(saved.port);
    token.value = saved.token;
  } else token.focus();
});

form.addEventListener("submit", async (e) => {
  e.preventDefault();
  button.disabled = true;
  delete status.dataset.tone;
  status.textContent = "Testing…";
  const result = await pair(
    { port: port.value, token: token.value },
    { save: (p) => ext.storage.local.set({ [PAIRING_KEY]: p }), send: (ev, p) => send(ev, p) },
  );
  if (result.result) {
    ext.runtime.sendMessage({ kind: "pair-result", result: result.result } satisfies PairResultMessage).catch(() => {});
  }
  status.dataset.tone = result.tone;
  status.textContent = result.text;
  button.disabled = false;
});
