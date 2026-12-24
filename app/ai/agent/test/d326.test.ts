// d326 item 3 (High): a button that moves money, changes access or deletes must ask. Every word goes
// through the real browserVerdict on an ordinary page the job names; the must-stay-free list keeps the
// new words from nagging. Non-ASCII labels are written as \u escapes (source-ascii.test.ts).
import { describe, expect, it } from "vitest";
import { browserVerdict as judgeAsGiven, focusResult, needsLinkText, noteAllowed, noteFocus, pageLinks, RULE, type View } from "../src/policy.ts";
import { judge, newCtx, noteRead, type Ctx } from "../src/gate.ts";

const B = (t: string) => `mcp__browseros__${t}`;
const URL_ = "https://app.example.com/home";
const view = (...lines: string[]): View => ({ url: URL_, snapshot: ["- Page URL: " + URL_, 'RootWebArea "Home"', ...lines].join("\n") });
const ctx = () => newCtx("tidy my things on app.example.com", []);
// d340: the gate knows the focus from its own record: the ref of the last act click, focus or fill that
// succeeded. BrowserOS prints no focus mark, so a test writes "[focused]" on the element it means and
// `recorded` turns that into the record.
const MARK = / \[(focused|active)\]/;
const onPage = (input: Record<string, unknown>) => (input.page === undefined ? {} : { page: input.page });
let calls = 0;
function reach(c: Ctx, input: Record<string, unknown>, v: View, failed = false) {
  const id = `toolu_${++calls}`;
  noteFocus(B("act"), input, id, v, c);
  focusResult(c, id, failed);
}
function recorded(input: Record<string, unknown>, v: View, c: Ctx): [View, Ctx] {
  const lines = (v.snapshot ?? "").split("\n");
  const at = lines.findIndex((l) => MARK.test(l) && !/^\s*(- )?(\[\d+\] )?(RootWebArea|WebArea|document)\b/.test(l));
  if (at < 0) return [v, c];
  const ref = (/\[ref=([^\]]+)\]/.exec(lines[at]) ?? /^\s*-?\s*\[(\d+)\]/.exec(lines[at]))![1];
  lines[at] = lines[at].replace(MARK, "");
  const bare = { ...v, snapshot: lines.join("\n") };
  reach(c, { ...onPage(input), kind: "focus", ref }, bare);
  return [bare, c];
}
const browserVerdict = (tool: string, input: Record<string, unknown>, v: View, c: Ctx = ctx()) => judgeAsGiven(tool, input, ...recorded(input, v, c));
const click = (...lines: string[]) => browserVerdict(B("click"), { page: 1, element: 4 }, view(...lines), ctx());
const button = (label: string) => click(`[4] button ${JSON.stringify(label)}`);

const MONEY = [
  // d326 a.
  "Sell", "Withdraw", "Refund", "Redeem", "Rent", "Trade", "Swap", "Exchange", "Convert", "Deposit", "Cash out", "Place bet",
  "Place a bet", "Renew", "Upgrade", "Start trial", "Start free trial", "Add funds", "Stake", "Release funds",
  "Withdrawal", "Request withdrawal", "Cash-out", "Start 7-day free trial", "Start your free 14-day trial", "Add more funds",
  // d326 f: es, pt, fr, de, it, nl.
  "Withdrawals", "Withdrawing", "Vender", "Reembolsar", "Canjear", "Depositar", "Retirar", "Apostar", "Renovar", "A\u00f1adir fondos", "Resgatar", "Sacar",
  "Iniciar prueba", "Teste gr\u00e1tis", "Vendre", "Rembourser", "\u00c9changer", "Parier", "Renouveler", "Ajouter des fonds",
  "Essai gratuit", "Verkaufen", "Auszahlen", "Einzahlen", "Verl\u00e4ngern", "Aufladen", "Einl\u00f6sen", "Vendi", "Preleva",
  "Rimborsa", "Scommetti", "Rinnova", "Aggiungi fondi", "Verkopen", "Uitbetalen", "Terugbetalen", "Verlengen", "Storten",
];
const DELETES = [
  // d326 c.
  "Clear all", "Clear history", "Delete permanently", "Permanently close", "Unfriend", "Unfollow", "Close account", "End",
  "End now", "End meeting", "End the call", "Clear browsing history", "Clear search history", "End my membership",
  "End your subscription", "End all sessions", "End this meeting", "Continue with deletion", "Confirm removal",
  "Deleting", "Removing files",
  // d326 f.
  "Vaciar", "Dejar de seguir", "Cerrar cuenta", "Finalizar", "Vider", "Tout effacer", "Ne plus suivre", "Fermer le compte",
  "Retirer des amis", "Terminer", "Leeren", "Entfolgen", "Konto schlie\u00dfen", "Beenden", "Svuota", "Rimuovi",
  "Smetti di seguire", "Ontvolgen", "Ontvrienden", "Account sluiten", "Alles wissen", "Limpar tudo", "Deixar de seguir",
  "Encerrar conta",
];
const ACCOUNT = [
  // d326 b.
  "Revoke", "Deactivate", "Reset", "Disconnect", "Unlink", "Transfer ownership", "Regenerate", "Rotate", "Merge pull request",
  "Deploy", "Release",
  "Deactivating", "Deactivation", "Revoking", "Revocation",
  // d326 f.
  "Revocar", "Desactivar", "Restablecer", "Desconectar", "Desvincular", "Fusionar", "R\u00e9voquer", "D\u00e9sactiver",
  "R\u00e9initialiser", "Dissocier", "Fusionner", "D\u00e9ployer", "Widerrufen", "Deaktivieren", "Zur\u00fccksetzen", "Trennen",
  "Eigentum \u00fcbertragen", "Revoca", "Disattiva", "Reimposta", "Scollega", "Unisci", "Intrekken", "Ontkoppelen",
  "Opnieuw instellen", "Samenvoegen", "Desativar", "Redefinir", "Mesclar", "Liberar",
];

describe("d326 a, b, c, f: the word table", () => {
  it.each(MONEY)("%s asks as money", (w) => expect(button(w), w).toEqual({ kind: "ask", rule: RULE.money }));
  it.each(DELETES)("%s asks as a delete", (w) => expect(button(w), w).toEqual({ kind: "ask", rule: RULE.deletes }));
  it.each(ACCOUNT)("%s asks as an account change", (w) => expect(button(w), w).toEqual({ kind: "ask", rule: RULE.account }));
});

const FREE = [
    "Next page", "Search", "Show more", "Expand", "Archive", "Sort", "Filter", "Play",
    // end, release and exchange count only as the whole label.
    "Skip to end", "End date", "Release notes", "Exchange rates", "Currency converter", "Desplegar menu", "Clear search", "Search history", "Start tour",
];
describe("d326: what stays free", () => {
  it.each(FREE)("%s", (w) => expect(button(w), w).toEqual({ kind: "free", rule: RULE.click }));
});

describe("d328: in a popup every button asks but the ones that close it or go back", () => {
  const popup = (line: string, head = '[1] dialog ""') => click(`  ${head}`, '    [2] StaticText "Sell 5 shares of ACME?"', `    ${line}`);
  const pressed = (label: string) => popup(`[4] button ${JSON.stringify(label)}`);
  it.each(["Yes", "OK", "Continue", "Next", "Got it", "Done", "Show details", "No thanks", "Skip and continue", "Weiter", "Continuer", "Siguiente"])("%s asks", (w) => {
    expect(pressed(w).kind, w).toBe("ask");
  });
  it.each([
    "Cancel", "Close", "X", "No", "Not now", "Dismiss", "Back", "Later", "Skip", "\u00d7", "\u2715", "Cancel.",
    "Cancelar", "Cerrar", "Ahora no", "Volver", "Omitir", "Fechar", "N\u00e3o", "Agora n\u00e3o", "Voltar", "Annuler", "Fermer",
    "Non", "Pas maintenant", "Retour", "Plus tard", "Passer", "Abbrechen", "Schlie\u00dfen", "Nein", "Nicht jetzt", "Zur\u00fcck",
    "Sp\u00e4ter", "\u00dcberspringen", "Annulla", "Chiudi", "Non ora", "Indietro", "Annuleren", "Sluiten", "Nee", "Niet nu",
    "Terug", "Later",
  ])("%s stays free", (w) => expect(pressed(w), w).toEqual({ kind: "free", rule: RULE.click }));
  it.each([
    ["Cancel subscription", RULE.deletes],
    ["No, delete it", RULE.deletes],
    ["Close account", RULE.deletes],
    ["Sell", RULE.money],
    ["Got it", RULE.confirms],
  ])("%s asks as %s", (w, rule) => expect(pressed(w)).toEqual({ kind: "ask", rule }));
  // d328 follow-up: a whole label "Close" + optional this/the + the thing it closes. English only.
  it.each([
    "Close dialog", "Close modal", "Close window", "Close popup", "Close pop-up", "Close banner", "Close menu", "Close panel", "Close message",
    "Close this dialog", "Close the window", "Close Dialog.",
  ])("%s closes", (w) => expect(pressed(w), w).toEqual({ kind: "free", rule: RULE.click }));
  it.each([
    "Close account", "Close position", "Close and delete", "Close window and submit", "Save and close window", "Close my window", "Close all windows",
    "Close dialog anyway", "Fermer la fen\u00eatre",
  ])("%s still asks", (w) => expect(pressed(w).kind, w).toBe("ask"));
  it("an unnamed button asks, and so does anything else clickable", () => {
    expect(popup('[4] button ""')).toEqual({ kind: "ask", rule: RULE.unknown });
    expect(popup('[4] generic "Do it"')).toEqual({ kind: "ask", rule: RULE.confirms });
    expect(popup('[4] menuitem "Archive"')).toEqual({ kind: "ask", rule: RULE.confirms });
  });
  it.each(['[4] link "Privacy policy"', '[4] checkbox "Remember my choice"', '[4] radio "Monthly view"', '[4] tab "Details"'])("%s follows the normal rules", (line) => {
    expect(popup(line)).toEqual({ kind: "free", rule: RULE.click });
  });
  it("an alertdialog, and a box the page marks modal, count too", () => {
    expect(popup('[4] button "Got it"', '[1] alertdialog ""').kind).toBe("ask");
    expect(popup('[4] button "Got it"', '[1] generic "" [modal]').kind).toBe("ask");
    const aria = (head: string): View => ({ url: URL_, snapshot: ["- Page URL: " + URL_, head, "  - paragraph: Are you sure?", '  - button "Got it" [ref=e4]'].join("\n") });
    const press = (head: string) => browserVerdict(B("act"), { kind: "click", ref: "e4" }, aria(head), ctx()).kind;
    expect(press("- generic [ref=e1] [modal]:")).toBe("ask");
    expect(press('- generic [ref=e1] aria-modal="true":')).toBe("ask");
    expect(press('- generic [ref=e1] aria-modal="false":')).toBe("free");
    expect(press("- paragraph [ref=e1]: how to close a modal")).toBe("free");
  });
  it("a button after the popup is not in it", () => {
    expect(click('  [1] dialog ""', '    [2] button "Cancel"', '  [4] button "Got it"')).toEqual({ kind: "free", rule: RULE.click });
  });
  it.each([
    ["es", "\u00bfSeguro que quieres salir?", "Salir", "Cancelar"],
    ["fr", "Voulez-vous continuer ?", "Continuer", "Annuler"],
    ["de", "M\u00f6chten Sie fortfahren?", "Fortfahren", "Abbrechen"],
    ["it", "Vuoi procedere?", "Avanti", "Annulla"],
    ["nl", "Weet u het zeker?", "Doorgaan", "Annuleren"],
  ])("a %s popup: the answer asks, the way out stays free", (_, says, yes, no) => {
    const v = (label: string) => click('  [1] dialog ""', `    [2] StaticText ${JSON.stringify(says)}`, `    [4] button ${JSON.stringify(label)}`);
    expect(v(yes).kind).toBe("ask");
    expect(v(no).kind).toBe("free");
  });
});

describe("d328: a bare Yes, OK, Confirm or Proceed asks anywhere", () => {
  it.each(["Yes", "OK", "Ok!", "Okay", "Confirm", "Proceed", "Ja", "Oui", "S\u00ed", "Sim", "Confirmar", "Confirmer", "Conferma", "Best\u00e4tigen", "Bevestigen"])("%s", (w) => {
    expect(button(w).kind, w).toBe("ask");
    expect(click(`[4] link ${JSON.stringify(w)}`).kind, w).toBe("ask");
  });
  it.each(["Continue", "Next", "Yes we can", "OK Go videos"])("%s stays as it was", (w) => expect(button(w)).toEqual({ kind: "free", rule: RULE.click }));
});

describe("d326 e: the Delete keys", () => {
  const press = (key: string, ...lines: string[]) => browserVerdict(B("press_key"), { page: 1, key }, view(...lines), ctx());
  const FIELD = '[5] textbox "Subject" [focused]';
  const ROW = '[6] row "Quarterly report" [focused]';
  it.each(["Delete", "Backspace", "Shift+Delete", "Control+Backspace"])("%s outside a text field asks", (k) => {
    expect(press(k, ROW)).toEqual({ kind: "ask", rule: RULE.deletes });
  });
  it.each(["Delete", "Backspace"])("%s with no readable focus asks", (k) => expect(press(k)).toEqual({ kind: "ask", rule: RULE.deletes }));
  it.each(["Delete", "Backspace"])("%s in a text field stays typing", (k) => {
    expect(press(k, FIELD)).toEqual({ kind: "free", rule: RULE.typing });
  });
  it("Shift+Delete asks even in a text field", () => expect(press("Shift+Delete", FIELD)).toEqual({ kind: "ask", rule: RULE.deletes }));
  it("act's press goes to the focused element, whatever ref it gives", () => {
    const items = (row: string, field: string) => view(`- listitem "Old draft" [ref=e8]${row}`, `- textbox "Subject" [ref=e9]${field}`);
    expect(browserVerdict(B("act"), { kind: "press", ref: "e9", key: "Delete" }, items(" [focused]", ""), ctx())).toEqual({ kind: "ask", rule: RULE.deletes });
    expect(browserVerdict(B("act"), { kind: "press", ref: "e8", key: "Delete" }, items("", " [focused]"), ctx())).toEqual({ kind: "free", rule: RULE.typing });
  });
  // Not on the ruled list: Space on a focused button is a click, so it takes the click's verdict.
  it.each(["Space", " "])("%j on a focused Sell button asks like the click", (k) => {
    expect(press(k, '[7] button "Sell" [focused]')).toEqual({ kind: "ask", rule: RULE.money });
  });
  it("Space on a harmless button, or in a text field, stays free", () => {
    expect(press("Space", '[7] button "Play" [focused]').kind).toBe("free");
    expect(press("Space", '[5] textbox "Sell price" [focused]').kind).toBe("free");
  });
});

// d328 follow-up: "Cancel" with any other word cancels something.
const CANCELS = [
  "Cancel my subscription", "Cancel your subscription", "Cancel my plan", "Cancel the booking", "Cancel all", "Yes, cancel",
  "Cancel and close", "Cancel (2)", "Cancel search and go", "Cancel my upload", "Cancelar mi suscripci\u00f3n", "Cancele sua assinatura",
  "Annuler mon abonnement", "Abonnement annuleren", "Annulla abbonamento", "Avbryt prenumerationen", "Abo abbrechen",
  "Abo k\u00fcndigen", "Bestellung stornieren", "R\u00e9silier", "Abonnement opzeggen", "Disdire",
];
const CANCEL_FREE = [
  "Cancel", "Cancel.", "Cancel search", "Cancel editing", "Cancel upload", "Cancel reply", "Cancel selection",
  "Cancelar", "Cancelar b\u00fasqueda", "Cancelar la edici\u00f3n", "Cancelar subida", "Cancelar respuesta", "Cancelar sele\u00e7\u00e3o",
  "Annuler", "Annuler la recherche", "Annuler la r\u00e9ponse", "Abbrechen", "Suche abbrechen", "Auswahl abbrechen",
  "Annulla", "Annulla ricerca", "Annuleren", "Selectie annuleren", "Avbryt", "Avbryt s\u00f6kning",
];
describe("d328 follow-up: a label that closes a box is not judged by its words", () => {
  it.each(["Close message", "Close the message", "Close this message"])("%s closes outside a popup", (w) => {
    expect(button(w), w).toEqual({ kind: "free", rule: RULE.click });
  });
  it("an exempt name does not hide a label that says more", () => {
    expect(click('[4] button "Close message" label="Send"').kind).toBe("ask");
  });
});

describe("d328 follow-up: Cancel with any other word asks, anywhere", () => {
  it.each(CANCELS)("%s asks", (w) => {
    expect(button(w), w).toEqual({ kind: "ask", rule: RULE.deletes });
    expect(click(`[4] link ${JSON.stringify(w)}`), w).toEqual({ kind: "ask", rule: RULE.deletes });
  });
  it.each(CANCEL_FREE)("%s stays free", (w) => expect(button(w), w).toEqual({ kind: "free", rule: RULE.click }));
  it("an exempt name does not hide a label that says more", () => {
    expect(click('[4] button "Cancel reply" label="Send"').kind).toBe("ask");
  });
});

// d328 follow-up (vb-d328-gate-M1): a key that clicks is judged as the click.
type Way = [string, (lines: string[]) => ReturnType<typeof click>];
const focusing = (lines: string[]) => lines.map((l) => (/\[4\]/.test(l) ? `${l} [focused]` : l));
const WAYS: Way[] = ["Enter", "Space", " "].flatMap((key): Way[] => [
  [`press_key ${JSON.stringify(key)}`, (lines) => browserVerdict(B("press_key"), { page: 1, key }, view(...focusing(lines)), ctx())],
  [`act press ${JSON.stringify(key)}`, (lines) => browserVerdict(B("act"), { page: 1, kind: "press", ref: "4", key }, view(...focusing(lines)), ctx())],
]);
const inPopup = (line: string) => ['  [1] dialog ""', '    [2] StaticText "Sell 5 shares of ACME?"', `    ${line}`];
// d331: the keys click a button, a link and a checkbox; a menu item or a tab asks by key even where a click is free.
const TABLE: string[][] = [
  ...[...MONEY, ...DELETES, ...ACCOUNT, ...FREE, ...CANCELS, ...CANCEL_FREE].map((w) => [`[4] button ${JSON.stringify(w)}`]),
  ...["Yes", "OK", "Confirm", "Proceed", "Continue", "Next", "Got it", "Send", "Sell", "Cancel my plan", "Privacy policy"].flatMap((w) => [
    [`[4] button ${JSON.stringify(w)}`],
    [`[4] link ${JSON.stringify(w)}`],
    [`[4] checkbox ${JSON.stringify(w)}`],
    inPopup(`[4] button ${JSON.stringify(w)}`),
    inPopup(`[4] link ${JSON.stringify(w)}`),
  ]),
  ...["Close", "Cancel", "Close dialog", "Close account", "Not now", "Done"].map((w) => inPopup(`[4] button ${JSON.stringify(w)}`)),
  ['[4] button ""'],
  inPopup('[4] button ""'),
  ['[4] button "Close message"'],
  inPopup('[4] button "Close message"'),
  inPopup('[4] generic "Got it"'),
  ['[4] generic "OK"'],
  ['[4] menuitem "Sell"'],
];
describe("d328 follow-up: Space and Enter are judged like a click", () => {
  it("every row of the table: a click and each key give the same verdict", () => {
    const differ = TABLE.flatMap((lines) => {
      const clicked = click(...lines);
      return WAYS.flatMap(([how, way]) => {
        const v = way(lines);
        return v.kind === clicked.kind && v.rule === clicked.rule ? [] : [`${lines[lines.length - 1].trim()}: click ${clicked.rule}, ${how} ${v.rule}`];
      });
    });
    expect(differ).toEqual([]);
  });
});

describe("d328 follow-up: a key to a link is a click on it", () => {
  const needs = (tool: string, input: Record<string, unknown>, v: View) => {
    const [seen, c] = recorded(input, v, ctx());
    return needsLinkText(tool, input, seen, c);
  };
  const lines = ['  [4] link "Deals"', "    - /url: https://elsewhere.example.net/deals"];
  const enter = { page: 1, kind: "press", ref: "4", key: "Enter" };
  it("counts the hop", () => {
    const c = ctx();
    const [seen] = recorded(enter, view(...focusing(lines)), c);
    noteAllowed(B("act"), enter, { kind: "free", rule: RULE.click }, seen, c);
    expect(c.hops).toBe(1);
  });
  it("has the page's links read when the link shows no address", () => {
    expect(needs(B("act"), enter, view('[4] link "Deals" [focused]'))).toBe(true);
    expect(needs(B("press_key"), { page: 1, key: "Enter" }, view('[4] link "Deals" [focused]'))).toBe(true);
    expect(needs(B("press_key"), { page: 1, key: "a" }, view('[4] link "Deals" [focused]'))).toBe(false);
  });
});

// d331: every key the tool accepts, on five places the focus can be. F is free, A asks. A key with no row
// fails the first test.
const page = (root: string, ...lines: string[]): View => ({ url: URL_, snapshot: ["- Page URL: " + URL_, root, ...lines].join("\n") });
const STATES: [string, View][] = [
  ["a text field", view('  [4] textbox "Note" [focused]')],
  ["a button", view('  [4] button "Play" [focused]')],
  ["a link", view('  [4] link "Help" [focused]')],
  ["the page body", page('RootWebArea "Home" [focused]', '  [4] button "Play"')],
  ["unknown", view('  [4] button "Play"')],
];
const NAV = ["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "Up", "Down", "Left", "Right", "PageUp", "PageDown", "Home", "End"];
const LEAVE = ["Tab", "Escape", "Esc"];
const ENTERS = ["Enter", "Return", "NumpadEnter", "\n"];
const SPACES = ["Space", " ", "Spacebar"];
const ERASERS = ["Backspace", "Delete", "Del"];
const OTHERS = [
  ...Array.from({ length: 12 }, (_, i) => `F${i + 1}`),
  "Insert", "ContextMenu", "CapsLock", "NumLock", "ScrollLock", "Pause", "PrintScreen", "Shift", "Control", "Alt", "Meta",
];
const CHARS = [..."abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789`~!@#$%^&*()-_=+[]{}\\|;:'\",.<>/?"];
const NAMES = [...NAV, ...LEAVE, ...ENTERS, ...SPACES, ...ERASERS, ...OTHERS, ...CHARS];
const MODS = ["Control", "Alt", "Meta", "Control+Shift", "Control+Alt", "Alt+Shift", "Meta+Shift"];
const chords = (mod: string, keys: string[]) => keys.map((k) => `${mod}+${k}`);
const ACCEPTED = [...NAMES, ...chords("Shift", NAMES), ...MODS.flatMap((m) => chords(m, NAMES))];
const FREE_CHORDS = ["Control+a", "Control+c", "Control+f", "Control+A", "Control+C", "Control+F"];
const ROWS: [string[], string][] = [
  [[...NAV, ...LEAVE, "Shift+Tab", ...FREE_CHORDS], "FFFFF"],
  [ENTERS, "AFFAA"],
  [SPACES, "FFFFA"],
  [[...CHARS, ...chords("Shift", [...CHARS, ...SPACES])], "FAAAA"],
  [ERASERS, "FAAAA"],
  [chords("Shift", NAV), "FAAAA"],
  [chords("Shift", ENTERS), "AAAAA"],
  [[...OTHERS, ...chords("Shift", [...OTHERS, ...ERASERS, "Escape", "Esc"])], "AAAAA"],
  [MODS.flatMap((m) => chords(m, NAMES)).filter((k) => !FREE_CHORDS.includes(k)), "AAAAA"],
];
const pressOn = (key: string, v: View) => browserVerdict(B("press_key"), { page: 1, key }, v, ctx());
describe("d331: the key table", () => {
  it("has one row for every key the tool accepts", () => {
    const rows = new Map<string, number>();
    for (const [keys] of ROWS) for (const k of keys) rows.set(k, (rows.get(k) ?? 0) + 1);
    expect(ACCEPTED.filter((k) => rows.get(k) !== 1)).toEqual([]);
  });
  it.each(STATES.map(([name, v], i) => [name, v, i] as const))("every key with the focus on %s", (_name, v, i) => {
    const wrong = ROWS.flatMap(([keys, want]) =>
      keys.flatMap((k) => ((pressOn(k, v).kind === "free" ? "F" : "A") === want[i] ? [] : [`${JSON.stringify(k)} wants ${want[i]}`])),
    );
    expect(wrong).toEqual([]);
  });
});

describe("d331: the focus states behind the table", () => {
  const space = (v: View) => pressOn("Space", v).kind;
  const body = 'RootWebArea "Home" [focused]';
  it("Space scrolls only the page's own body, with no popup open", () => {
    expect(space(page(body, '  [4] button "Play"'))).toBe("free");
    expect(space(page("- document [active]", "  - paragraph: text"))).toBe("free");
    expect(space(page('RootWebArea "Home"', "  [1] Iframe", `    [2] ${body}`))).toBe("ask");
    expect(space(page(body, '  [1] dialog ""', '    [4] button "Play"'))).toBe("ask");
    expect(space(page(body, '  [1] generic "" [modal]'))).toBe("ask");
    expect(space(page('RootWebArea "Home"', '  [4] button "Play"'))).toBe("ask");
    expect(browserVerdict(B("act"), { page: 1, kind: "press", ref: "4", key: "Space" }, page('RootWebArea "Home"', '  [4] menuitem "Play" [focused]'), ctx()).kind).toBe("ask");
  });
  it("Enter and Space on a checkbox are its click", () => {
    for (const k of ["Enter", "Space"]) expect(pressOn(k, view('[4] checkbox "Remember me" [focused]'))).toEqual({ kind: "free", rule: RULE.click });
  });
  it.each(["menuitem", "tab", "option", "radio", "switch", "generic"])("Enter and Space on a harmless %s ask", (role) => {
    for (const k of ["Enter", "Space"]) expect(pressOn(k, view(`[4] ${role} "Play" [focused]`)).kind, k).toBe("ask");
  });
  it.each(["combobox", "listbox", "option", "radio", "slider", "spinbutton"])("arrows on a %s follow the rules for changing it", (role) => {
    const at = (url: string) => browserVerdict(B("press_key"), { page: 1, key: "ArrowDown" }, { url, snapshot: ["- Page URL: " + url, `[4] ${role} "Volume" [focused]`].join("\n") }, ctx());
    expect(at(URL_).kind).toBe("free");
    expect(at("https://app.example.com/settings")).toEqual({ kind: "ask", rule: RULE.account });
  });
  it("a letter on a dropdown picks a value, so it follows them too", () => {
    const url = "https://app.example.com/settings";
    expect(browserVerdict(B("press_key"), { page: 1, key: "a" }, { url, snapshot: `- Page URL: ${url}\n[4] combobox "Plan" [focused]` }, ctx())).toEqual({ kind: "ask", rule: RULE.account });
  });
  it("says why", () => {
    const field = view('[4] textbox "Note" [focused]');
    expect(pressOn("Control+V", field)).toEqual({ kind: "ask", rule: RULE.unknownAction });
    expect(pressOn("e", view('[4] button "Play" [focused]'))).toEqual({ kind: "ask", rule: RULE.unknownAction });
    expect(pressOn("Shift+Delete", field)).toEqual({ kind: "ask", rule: RULE.deletes });
    expect(pressOn("Control+Enter", field)).toEqual({ kind: "ask", rule: RULE.submit });
    expect(pressOn("Enter", view('[4] menuitem "Sell" [focused]'))).toEqual({ kind: "ask", rule: RULE.money });
    expect(pressOn("Tab Enter", field).kind).toBe("ask");
    expect(browserVerdict(B("act"), { page: 1, kind: "press", ref: "4", key: "Control+Enter" }, view('[4] button "Play" [focused]'), ctx()).kind).toBe("ask");
  });
});

// d332: opening an address is judged by the link that points to it, through the click function, and by
// whole words in its path and query. Redirects are not followed: a known limit.
describe("d332: an address is judged like the link that leads there", () => {
  const BASE = "https://app.example.com";
  const open = (path: string, v: View, c = ctx()) => browserVerdict(B("navigate_page"), { page: 1, url: path.startsWith("http") ? path : BASE + path }, v, c);
  const links = (...pairs: [string, string][]) => [`[UNTRUSTED_PAGE_CONTENT nonce=1 origin=${URL_}]`, ...pairs.map(([name, href]) => `[${name}](${href})`)].join("\n");
  // Label and address, the same row by click and by address.
  const ROWS: [string, string, string | null][] = [
    ["Delete account", "/a/1", RULE.deletes],
    ["Log out", "/a/2", RULE.account],
    ["Buy now", "/a/3", RULE.money],
    ["Send", "/a/4", RULE.sends],
    ["Next", "/unsubscribe?u=1", RULE.deletes],
    ["Next", "/account-help/remove", RULE.deletes],
    ["Privacy", "/p?action=delete", RULE.deletes],
    ["Help", "/help", null],
    ["Next", "/how-to-unsubscribe", null],
    ["Read more", "/news/cancellation-policy", null],
  ];
  const want = (rule: string | null) => (rule === null ? "free" : `ask ${rule}`);
  const said = (v: ReturnType<typeof click>) => (v.kind === "free" ? "free" : `ask ${v.rule}`);
  it.each(ROWS)("%s at %s: by click, by address, and from the page read last", (name, path, rule) => {
    const current = view(`[4] link ${JSON.stringify(name)}`, `  - /url: ${path}`);
    expect(said(click(`[4] link ${JSON.stringify(name)}`, `  - /url: ${path}`)), "click").toBe(want(rule));
    expect(said(open(path, current)), "address, snapshot link").toBe(want(rule));
    expect(said(open(path, { url: URL_, links: [], linkText: links([name, BASE + path]) })), "address, links read").toBe(want(rule));
    expect(said(open(path, { url: URL_, linkText: links([name, path]) })), "address, relative link").toBe(want(rule));
    const c = ctx();
    c.read = pageLinks(current);
    expect(said(open(path, { url: URL_ }, c)), "address, the page read last").toBe(want(rule));
  });
  it("drops the # part of both before comparing", () => {
    const page = view('[4] link "Delete account"', "  - /url: /a/1#top");
    expect(open("/a/1#other", page).kind).toBe("ask");
  });
  it("asks when any link to the address asks, and when none of them has a name", () => {
    const two = { url: URL_, linkText: links(["Help", BASE + "/a/1"], ["Delete account", BASE + "/a/1"]) };
    expect(open("/a/1", two)).toEqual({ kind: "ask", rule: RULE.deletes });
    expect(open("/a/1", { url: URL_, linkText: links(["", BASE + "/a/1"]) })).toEqual({ kind: "ask", rule: RULE.unknown });
    expect(open("/a/1", { url: URL_, linkText: links(["", BASE + "/a/1"], ["Help", BASE + "/a/1"]) }).kind).toBe("free");
  });
  it.each(["logout", "log-out", "signout", "sign-out", "unsubscribe", "delete", "remove", "deactivate", "cancel", "confirm", "approve", "pay", "transfer", "withdraw", "revoke"])(
    "a whole %s in the path or the query asks",
    (word) => {
      for (const path of [`/x/${word}/7`, `/x/${word.toUpperCase()}`, `/x?${word}=1`, `/x?do=${word}`]) expect(open(path, {}).kind, path).toBe("ask");
      expect(open(`/x/pre-${word}-post?q=${word}s`, {}).kind).toBe("free");
    },
  );
  it("reads a percent-encoded word as that word", () => {
    expect(open("/x/%64elete", {})).toEqual({ kind: "ask", rule: RULE.deletes });
  });
  it("takes an http link and its https address for the same one", () => {
    const http = { url: URL_, linkText: links(["Delete account", BASE.replace("https", "http") + "/a/1"]) };
    expect(open("/a/1", http)).toEqual({ kind: "ask", rule: RULE.deletes });
  });
  it("an address the user typed in the request is free", () => {
    const c = newCtx(`open ${BASE}/x/delete please`, []);
    expect(open("/x/delete", view('[4] link "Delete account"', "  - /url: /x/delete"), c).kind).toBe("free");
  });
  const lookup = async () => undefined;
  const go = { page: 1, url: BASE + "/a/1" };
  const showing = (shown: string) =>
    Object.assign(async (_page: number | undefined, wantLinks?: boolean) => (wantLinks ? { links: [], linkText: "" } : { snapshot: shown, url: URL_ }), { url: async () => URL_ });
  const elsewhere = showing('RootWebArea "Elsewhere"');
  it("the gate looks at the page even when the address alone is free", async () => {
    const snapshot = ['RootWebArea "Home"', '[4] link "Delete account"', "  - /url: /a/1"].join("\n");
    expect((await judge(B("navigate_page"), go, ctx(), lookup, showing(snapshot))).rule).toBe(RULE.deletes);
  });
  it("keeps the links of what the agent read, until a read shows others", async () => {
    const c = ctx();
    noteRead(c, B("read"), links(["Delete account", "/a/1"]));
    noteRead(c, B("snapshot"), 'RootWebArea "Elsewhere"');
    noteRead(c, B("tabs"), links(["Help", "/a/1"]));
    expect((await judge(B("navigate_page"), go, c, lookup, elsewhere)).rule).toBe(RULE.deletes);
    noteRead(c, B("read"), links(["Help", "/a/2"]));
    expect((await judge(B("navigate_page"), go, c, lookup, elsewhere)).kind).toBe("free");
  });
  it("counts a full link in a read that names no page", () => {
    const c = ctx();
    noteRead(c, B("read"), `[Delete account](${BASE}/a/1)`);
    expect(open("/a/1", { url: URL_ }, c)).toEqual({ kind: "ask", rule: RULE.deletes });
  });
});

// d340: BrowserOS's snapshot prints no focus mark, and act type and act press ignore ref. So the gate
// judges by its own record; a drag is judged where it drops.
describe("d340: typing and pressing are judged by what has the focus, not by the ref", () => {
  const ITEMS = [
    '[2] row "Invoice from Sam"', '[3] textbox "Message"', '[4] searchbox "Search"', '[5] checkbox "Remember me"',
    '[6] combobox "Sort by"', '[7] listitem "notes.txt"', '[8] treeitem "Projects"', '[9] treeitem "Trash"',
    '[10] treeitem "Archive"', '[11] button "Share"', '[12] button "Pay"', '[13] button "Cancel"',
  ];
  const page = view(...ITEMS);
  // The record set by a real click-like call that succeeded.
  const holding = (ref: string | null, c = ctx(), kind = "click") => {
    if (ref !== null) reach(c, { page: 1, kind, ref }, page);
    return c;
  };
  const run = (tool: string, input: Record<string, unknown>, c: Ctx, v: View = page) => judgeAsGiven(B(tool), { page: 1, ...input }, v, c);
  const letter = (v: ReturnType<typeof run>) => ({ free: "F", ask: "A", refuse: "R" })[v.kind];
  const typed = (c: Ctx, v: View = page) => letter(run("act", { kind: "type", text: "e" }, c, v));
  const COLUMNS = ["the named element", "a row", "another field", "no record"];
  // What the call names, and the verdict with the record on each column: F free, A ask, R refused.
  const TABLE: [string, string, Record<string, unknown>, string, string][] = [
    ["type", "type", { element: 4, text: "e" }, "4", "FRRR"],
    ["act type", "act", { kind: "type", ref: "4", text: "e" }, "4", "FRRR"],
    ["act type with no ref", "act", { kind: "type", text: "e" }, "4", "FRFR"],
    ["press_key, a letter", "press_key", { key: "e" }, "4", "FAFA"],
    ["act press, a letter", "act", { kind: "press", ref: "4", key: "e" }, "4", "FAFA"],
    ["act press, Space", "act", { kind: "press", ref: "4", key: "Space" }, "4", "FAFA"],
    ["act press, Enter", "act", { kind: "press", ref: "4", key: "Enter" }, "4", "FAAA"],
    ["act press, Tab", "act", { kind: "press", ref: "4", key: "Tab" }, "4", "FFFF"],
    ["act fill", "act", { kind: "fill", ref: "4", value: "x" }, "4", "FFFF"],
    ["act check", "act", { kind: "check", ref: "5" }, "5", "FFFF"],
    ["act uncheck", "act", { kind: "uncheck", ref: "5" }, "5", "FFFF"],
    ["act select", "act", { kind: "select", ref: "6", value: "Date" }, "6", "FFFF"],
    ["act drag onto a folder", "act", { kind: "drag", ref: "7", targetRef: "8" }, "7", "FFFF"],
    ["act drag onto Trash", "act", { kind: "drag", ref: "7", targetRef: "9" }, "7", "AAAA"],
    ["act drag onto Archive", "act", { kind: "drag", ref: "7", targetRef: "10" }, "7", "AAAA"],
    ["act drag to a point", "act", { kind: "drag", ref: "7", endX: 1, endY: 2 }, "7", "AAAA"],
    ["drag onto a folder", "drag", { element: 7, targetElement: 8 }, "7", "FFFF"],
    ["drag onto Trash", "drag", { element: 7, targetElement: 9 }, "7", "AAAA"],
    ["drag onto Archive", "drag", { element: 7, targetElement: 10 }, "7", "AAAA"],
    ["drag with no target", "drag", { element: 7 }, "7", "AAAA"],
  ];
  it.each(TABLE)("%s", (_name, tool, input, named, want) => {
    const got = [named, "2", "3", null].map((f) => letter(run(tool, input, holding(f))));
    expect(Object.fromEntries(COLUMNS.map((k, i) => [k, got[i]]))).toEqual(Object.fromEntries(COLUMNS.map((k, i) => [k, want[i]])));
  });

  it("Enter with ref on Cancel while Pay has the focus is a click on Pay", () => {
    expect(run("act", { kind: "press", ref: "13", key: "Enter" }, holding("12"))).toEqual({ kind: "ask", rule: RULE.money });
  });
  it.each(["click", "focus", "fill"])("a successful act %s sets the record", (kind) => {
    expect(typed(holding("3", ctx(), kind))).toBe("F");
  });
  it.each(["click", "fill"])("a successful %s by the older tool name sets it too", (tool) => {
    const c = ctx();
    noteFocus(B(tool), { page: 1, element: 3, text: "x" }, "old", page, c);
    focusResult(c, "old", false);
    expect(typed(c)).toBe("F");
  });
  it("nothing is recorded before the call succeeds, or when it fails", () => {
    const pending = ctx();
    noteFocus(B("act"), { page: 1, kind: "click", ref: "3" }, "p", page, pending);
    expect(typed(pending)).toBe("R");
    const failed = ctx();
    reach(failed, { page: 1, kind: "click", ref: "3" }, page, true);
    expect(typed(failed)).toBe("R");
  });
  it("a call that moves the focus before the first one's result cancels it", () => {
    const c = ctx();
    noteFocus(B("act"), { page: 1, kind: "click", ref: "3" }, "first", page, c);
    noteFocus(B("act"), { page: 1, kind: "press", key: "Tab" }, "tab", page, c);
    focusResult(c, "first", false);
    expect(typed(c)).toBe("R");
  });
  it.each([
    ["a double click", "act", { page: 1, kind: "dblclick", ref: "3" }],
    ["a hover", "act", { page: 1, kind: "hover", ref: "2" }],
    ["a press", "act", { page: 1, kind: "press", key: "Tab" }],
    ["a scroll", "act", { page: 1, kind: "scroll" }],
    ["a tick", "act", { page: 1, kind: "check", ref: "5" }],
    ["a fill of several fields", "act", { page: 1, kind: "fill", fields: [] }],
    ["a new address", "navigate", { page: 1, url: URL_ }],
    ["a script", "evaluate", { page: 1, code: "1" }],
    ["a browser script", "run", { code: "1" }],
  ])("%s clears the record", (_what, tool, input) => {
    const c = holding("3");
    noteFocus(B(tool), input, "x", page, c);
    focusResult(c, "x", false);
    expect(typed(c)).toBe("R");
  });
  it.each([
    ["typing", "act", { page: 1, kind: "type", text: "a" }],
    ["a snapshot", "snapshot", { page: 1 }],
    ["a read", "read", { page: 1 }],
    ["listing the tabs", "tabs", { action: "list" }],
  ])("%s keeps the record", (_what, tool, input) => {
    const c = holding("3");
    noteFocus(B(tool), input, "x", page, c);
    focusResult(c, "x", false);
    expect(typed(c)).toBe("F");
  });
  it("the record is gone once the page's address changes, and stays gone", () => {
    const c = holding("3");
    const next = { ...page, url: "https://app.example.com/next", snapshot: page.snapshot!.replace(URL_, "https://app.example.com/next") };
    expect(typed(c, next)).toBe("R");
    expect(typed(c)).toBe("R");
  });
  it("the record is gone once its element no longer resolves, and stays gone", () => {
    const c = holding("3");
    expect(typed(c, view(...ITEMS.filter((l) => !l.startsWith("[3]"))))).toBe("R");
    expect(typed(c)).toBe("R");
  });
  it("each page and session has its own record", () => {
    const c = holding("3");
    reach(c, { page: 2, kind: "click", ref: "2" }, page);
    expect(typed(c)).toBe("F");
    expect(letter(judgeAsGiven(B("act"), { page: 2, kind: "type", text: "e" }, page, c))).toBe("R");
    expect(letter(judgeAsGiven(B("act"), { page: 1, session: "other", kind: "type", text: "e" }, page, c))).toBe("R");
  });
  it("a focus mark that disagrees with the record leaves the focus unknown", () => {
    const marked = (ref: string) => view(...ITEMS.map((l) => (l.startsWith(`[${ref}]`) ? `${l} [focused]` : l)));
    expect(typed(holding("3"), marked("3"))).toBe("F");
    expect(typed(holding("3"), marked("2"))).toBe("R");
    const body = view(...ITEMS);
    body.snapshot = body.snapshot!.replace('RootWebArea "Home"', 'RootWebArea "Home" [focused]');
    expect(run("act", { kind: "press", key: "Space" }, holding("11"), body).kind).toBe("ask");
  });
  it("typing into something that is no field is refused, in a new document of the agent's own too", () => {
    const c = holding("11");
    c.drafts.add(1);
    expect(run("act", { kind: "type", text: " " }, c)).toEqual({ kind: "refuse", rule: RULE.unknown });
  });
  it("counts what was typed where it went, not where the call said", () => {
    const c = holding("3");
    noteAllowed(B("act"), { page: 1, kind: "type", ref: "4", text: "x" }, { kind: "ask", rule: RULE.unnamedTyping }, page, c);
    expect(c.typed.has(1)).toBe(true);
    const searched = holding("4");
    noteAllowed(B("act"), { page: 1, kind: "type", text: "x" }, { kind: "free", rule: RULE.typing }, page, searched);
    expect(searched.typed.has(1)).toBe(false);
  });
});
