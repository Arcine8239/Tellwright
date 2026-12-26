// t6-32 (decision 71): what a browser action does on its own and what waits for the user's yes.
// The agent acts unless the effect is irreversible, reaches other people, costs money, or changes
// accounts or settings. Decided from the element's role and name in the gate's own snapshot and from
// the page's URL, never from the model's arguments or the page's text; when unsure, it asks.
// Every verdict carries the rule that decided it, for the request and the timeline.
import type { Ctx } from "./gate.ts";
import { dialogAround, hrefOf, isFileUrl, hasPopup, pageFromSnapshot, refOf, resolveElement, type DialogInfo, type ElementInfo } from "./target.ts";
import { COMMON_WORDS } from "./common-words.ts";
import { parse } from "tldts";
import { domainToASCII } from "node:url";

// Stable ids (Dict FE words them through i18n, so a wording change never breaks the contract).
export const RULE = {
  // Auto.
  read: "reading",
  whisper: "whisper",
  // d326: a change on the Dashboard that doesn't ask.
  dashboard: "dashboard",
  open: "opening_page",
  // It would bring a window or a tab in front of what the user is doing. The card shows the general reason.
  focus: "takes_focus",
  click: "reversible_click",
  typing: "reversible_typing",
  // Ask.
  sends: "sends_to_people",
  money: "money",
  deletes: "deletes",
  account: "account_settings",
  upload: "upload",
  download: "download",
  submit: "form_submit",
  confirms: "confirms",
  unknown: "unknown_element",
  unknownPage: "unknown_page",
  unknownAction: "unknown_action",
  outside: "outside_whisper",
  document: "existing_document",
  // d326: the only reason to ask is that the block is pinned.
  pinned: "pinned_block",
  repeating: "repeating_job",
  script: "page_script",
  link: "sends_data_in_link",
  // The lead's ruling on the P0: the user's browsing history is private, and it would go to the model.
  history: "browsing_history",
  // Decision 83 (4): typing on a page whose site the user didn't give or name.
  unnamedTyping: "types_into_unnamed_site",
  // Decision 83 (8) and 83.5: the 21st free action on or to a host the user didn't give or name, once per job.
  many: "many_unnamed_sites",
  // Decision 83.1: a local or private address (an IP literal, localhost, .local, .internal, .lan, .home.arpa).
  local: "local_address",
  // Decision 83 (10): an http address whose https upgrade failed (the same http address again).
  insecure: "insecure_link",
  // Decision 83 (9), final: a click landed on a user-content host or redirector; the next action asks.
  landed: "landed_on_user_content",
} as const;

// url: decision 83 (10), the address to open instead (http upgraded to https on a site the user named).
// "refuse" (d340): denied with no card; only typing with no known text field to type into.
export type Verdict = { kind: "free" | "ask" | "refuse"; rule: string; url?: string };
// The gate's own look at the page: its snapshot, the page's URL (the snapshot's own, else BrowserOS's
// list), and for a navigation the links the page itself offers (BrowserOS's get_page_links).
// linkText: decision 83 (9), BrowserOS's read {format: "links"} answer as it came ([text](url) lines).
export type View = { snapshot?: string; url?: string; links?: string[]; linkText?: string };

const BROWSEROS = "mcp__browseros__";
const free = (rule: string): Verdict => ({ kind: "free", rule });
const ask = (rule: string): Verdict => ({ kind: "ask", rule });

// vc-t6-32-M1: names are matched after NFKD (accents dropped, full-width letters made plain) and case folding.
export const fold = (s: string) => s.normalize("NFKD").replace(/[\u0300-\u036f]/g, "").toLowerCase();

// d326: the words that move money, delete or change access, by language (en first, then es, pt, fr, de,
// it, nl), folded (accents dropped; \u00df stays).
const words = (...w: string[]) => new RegExp(`\\b(${w.join("|")})\\b`);
// Phrases that hold a word of another list ("retirer" is money, "transfer" too): matched first.
const PHRASES: [RegExp, string][] = [
  [words("transfer ownership", "transferir( la| a)? propi?edad(e)?", "transferer la propriete", "eigentum ubertragen", "inhaberschaft ubertragen", "trasferisci( la)? proprieta", "eigendom overdragen"), RULE.account],
  [words("retirer des amis", "retirer de la liste d'amis"), RULE.deletes],
];
const MONEY_NEW = words(
  "sell", "withdraw(al|als|ing)?", "refund", "redeem", "rent", "trade", "swap", "convert", "deposit", "cash[ -]?out", "place( a| your)? bet", "renew", "upgrade",
  "start( \\S+){0,4} trial", "add( more)? funds", "stake", "unstake", "release (the )?(funds|money)",
);
const MONEY_OTHER = words(
  "vender", "reembolsar", "canjear", "resgatar", "depositar", "apostar", "renovar", "retirar", "sacar", "intercambiar", "convertir", "permutar",
  "anadir fondos", "agregar fondos", "adicionar fundos", "(iniciar|comenzar)( la)? prueba", "prueba gratuita", "iniciar( o)? teste", "teste gratis", "alquilar", "alugar", "negociar",
  "vendre", "retirer", "rembourser", "echanger", "louer", "deposer", "encaisser", "parier", "miser", "renouveler", "mettre a niveau", "essai gratuit", "commencer l'essai", "ajouter des fonds",
  "verkaufen", "abheben", "auszahlen", "erstatten", "ruckerstatten", "einlosen", "tauschen", "umtauschen", "umwandeln", "konvertieren", "einzahlen", "wetten", "verlangern", "erneuern", "mieten", "upgraden", "aufladen", "testversion starten", "kostenlos testen", "handeln",
  "vendi", "vendere", "preleva", "prelevare", "ritira", "rimborsa", "rimborsare", "riscatta", "deposita", "depositare", "versare", "scambia", "scambiare", "converti", "convertire", "scommetti", "scommettere", "rinnova", "rinnovare", "incassa", "noleggia", "affitta", "aggiungi fondi", "inizia( la)? prova", "prova gratuita", "negozia",
  "verkopen", "verkoop", "uitbetalen", "geld opnemen", "terugbetalen", "inwisselen", "omwisselen", "ruilen", "omzetten", "converteren", "storten", "wedden", "inzetten", "verlengen", "huren", "opwaarderen", "geld toevoegen", "proefperiode starten", "gratis proberen", "handelen",
);
const DELETES_NEW = words(
  "clear all", "clear( \\S+){0,2} history", "permanently", "delet(ion|ing)", "remov(al|ing)", "unfriend", "unfollow", "close( my| your| this| the| all| our)? account",
  "end( (the|my|your|this|all|our|current))* (call|meeting|session|subscription|membership|plan|trial)s?",
);
const DELETES_OTHER = words(
  "kundigen", "stornieren", "resilier", "opzeggen", "disdire",
  "vaciar", "dejar de seguir", "cerrar( la| tu| mi)? cuenta", "permanentemente", "definitivamente", "limpiar (todo|historial)",
  "limpar (tudo|historico)", "deixar de seguir", "desfazer amizade", "(fechar|encerrar)( a| sua)? conta",
  "vider", "tout effacer", "effacer tout", "definitivement", "ne plus suivre", "se desabonner", "(fermer|cloturer)( le| mon| votre)? compte",
  "leeren", "endgultig", "dauerhaft", "entfreunden", "entfolgen", "nicht mehr folgen", "konto (schliessen|schlie\\u00dfen)",
  "svuota", "rimuovi", "definitivamente", "smetti di seguire", "chiudi( l')? ?account",
  "alles wissen", "geschiedenis wissen", "definitief", "ontvrienden", "ontvolgen", "niet meer volgen", "account sluiten",
);
const ACCOUNT_NEW = words("revo(ke|king|cation)", "deactivat(e|ing|ion)", "reset", "disconnect", "unlink", "regenerate", "rotate", "merge", "deploy");
const ACCOUNT_OTHER = words(
  "revocar", "desactivar", "restablecer", "desconectar", "desvincular", "regenerar", "rotar", "fusionar",
  "revogar", "desativar", "redefinir", "rotacionar", "mesclar", "implantar",
  "revoquer", "desactiver", "reinitialiser", "deconnecter", "dissocier", "delier", "regenerer", "fusionner",
  "widerrufen", "deaktivieren", "zurucksetzen", "trennen", "verknupfung aufheben", "neu generieren", "neu erzeugen", "rotieren", "zusammenfuhren", "bereitstellen", "deployen", "mergen",
  "revoca", "revocare", "disattiva", "disattivare", "reimposta", "ripristina", "disconnetti", "scollega", "rigenera", "ruota", "unisci", "distribuisci",
  "intrekken", "deactiveren", "uitschakelen", "opnieuw instellen", "resetten", "ontkoppelen", "opnieuw genereren", "roteren", "samenvoegen", "implementeren", "uitrollen",
);
// Words that are ordinary inside longer text ("End date", "Release notes"): only as the whole label.
const WHOLE: [string[], string][] = [
  [["end", "finalizar", "terminar", "terminer", "mettre fin", "beenden", "termina", "beeindigen", "encerrar", "wissen"], RULE.deletes],
  [["exchange", "converter"], RULE.money],
  [["release", "liberar", "freigeben", "rilascia", "vrijgeven", "desplegar", "deployer"], RULE.account],
];

// What an element's name or label says it does, first match wins, on folded text (this source stays ASCII).
const WORDS: [RegExp, string][] = [
  ...PHRASES,
  [
    /\b(pay|payment|buy|order|purchase|checkout|check out|subscribe|donate|transfer|tip|bid|book now|pagar|pagare|comprar|kaufen|bezahlen|zahlen|bestellen|acheter|payer|commander|acquista|acquistare|betalen|kopen)\b/,
    RULE.money,
  ],
  [MONEY_NEW, RULE.money],
  [MONEY_OTHER, RULE.money],
  [
    /\b(delete|remove|discard|trash|erase|empty|wipe|destroy|unsubscribe|block|report|leave|cancel (subscription|order|membership|plan|account|booking|reservation)|eliminar|elimina|supprimer|loschen|loeschen|entfernen|borrar|cancella|excluir|apagar|verwijderen)\b/,
    RULE.deletes,
  ],
  [DELETES_NEW, RULE.deletes],
  [DELETES_OTHER, RULE.deletes],
  [
    /\b(send|reply|reply all|forward|post|publish|share|invite|comment|tweet|retweet|repost|message|rsvp|respond|enviar|envoyer|senden|absenden|inviare|invia|verzenden|versturen|skicka|publicar|publier|pubblica|responder|repondre|antworten|partager|teilen|compartir|condividi|compartilhar|delen|plaatsen)\b/,
    RULE.sends,
  ],
  [
    /\b(sign in|signin|log in|login|sign out|log out|logout|sign up|signup|register|allow|authorize|authorise|grant|permit|connect|link account|accept|agree|consent|enable|disable|turn on|turn off|verify|password|two-factor|2fa|anmelden|einloggen|inloggen|connexion|se connecter|accedi|iniciar sesion|zulassen|erlauben|autoriser|permitir|consentire|akzeptieren|accepter|aceptar|accetta|aceitar)\b/,
    RULE.account,
  ],
  [ACCOUNT_NEW, RULE.account],
  [ACCOUNT_OTHER, RULE.account],
  [
    /\b(submit|save|confirm|apply|create|update|finish|complete|bestatigen|speichern|confirmer|enregistrer|valider|confirmar|guardar|conferma|salva|bevestigen|opslaan)\b/,
    RULE.submit,
  ],
];

// The label without icons, arrows or a trailing "now".
const bare = (s: string) => fold(s).replace(/^[^\p{L}\p{N}]+|[^\p{L}\p{N}]+$/gu, "").replace(/ now$/, "");
function wordsRule(e: ElementInfo): string | undefined {
  const text = fold(`${e.name} ${e.label ?? ""}`);
  const said = WORDS.find(([re]) => re.test(text))?.[1];
  if (said) return said;
  const labels = [bare(e.name), bare(e.label ?? "")];
  return WHOLE.find(([list]) => labels.some((l) => list.includes(l)))?.[1];
}

// d328: a popup's words can't be judged, so every button in one asks but those that only close it or go
// back (en, es, pt, fr, de, it, nl, sv); and a bare "Yes" asks anywhere, since sites draw popups of
// their own. Links and fields in a popup follow the normal rules.
type Element = ElementInfo & { dialog?: DialogInfo };
const CLOSES = new Set([
  "cancel", "close", "x", "no", "not now", "dismiss", "back", "later", "skip",
  "cancelar", "cerrar", "ahora no", "atras", "volver", "mas tarde", "despues", "omitir", "saltar",
  "fechar", "nao", "agora nao", "dispensar", "voltar", "mais tarde", "depois", "pular",
  "annuler", "fermer", "non", "pas maintenant", "ignorer", "retour", "plus tard", "passer",
  "abbrechen", "schliessen", "schlie\u00dfen", "nein", "nicht jetzt", "zuruck", "spater", "uberspringen",
  "annulla", "chiudi", "non ora", "indietro", "piu tardi", "salta",
  "annuleren", "sluiten", "nee", "niet nu", "terug", "later", "overslaan",
  "avbryt", "stang", "nej", "inte nu", "tillbaka", "senare", "hoppa over",
]);
// The close signs a button can be named by.
const CLOSE_SIGN = /^[\u00d7\u2715\u2716\u2573]$/;
const AGREES = new Set([
  "yes", "ok", "okay", "confirm", "proceed", "ja", "oui", "si", "sim", "vale", "confirmar", "confirmer", "conferma", "bestatigen", "bevestigen", "proceder", "procedi", "okej", "bekrafta", "akkoord",
]);
// In a popup everything else that can be clicked is a button: sites draw them as anything.
const NOT_BUTTON = new Set(["link", "textbox", "searchbox", "combobox", "checkbox", "radio", "switch", "spinbutton", "slider", "option", "tab", "listbox", "textarea"]);
const plain = (s: string) => fold(s).trim().replace(/^[^\p{L}\p{N}]+|[^\p{L}\p{N}]+$/gu, "");
const names = (e: ElementInfo) => [e.name, e.label ?? ""].map((s) => s.trim()).filter(Boolean);
const agrees = (e: ElementInfo) => names(e).some((s) => AGREES.has(plain(s)));
// "Close" and the thing it closes (d328 follow-up): English only, and nothing before or after.
const CLOSES_BOX = /^close(?: this| the)? (?:dialog|modal|window|popup|pop-up|banner|menu|panel|message)$/;
// A label that says more than the way out ("No, delete it") is not one.
const onlyCloses = (e: ElementInfo) => names(e).every((s) => CLOSE_SIGN.test(s) || CLOSES.has(plain(s)) || CLOSES_BOX.test(plain(s)));
// d328 follow-up: "Cancel" with anything before or after cancels something. Only these whole labels don't.
const CANCEL = /^(cancel|cancelar|cancela|cancele|annuler|annulez|abbrechen|annulla|annuleren|annuleer|avbryt)$/;
const CANCEL_ONLY = new Set([
  "cancel search", "cancel editing", "cancel upload", "cancel reply", "cancel selection",
  "cancelar busqueda", "cancelar la busqueda", "cancelar busca", "cancelar pesquisa", "cancelar edicion", "cancelar la edicion", "cancelar edicao",
  "cancelar subida", "cancelar carga", "cancelar carregamento", "cancelar respuesta", "cancelar resposta", "cancelar seleccion", "cancelar la seleccion", "cancelar selecao",
  "annuler la recherche", "annuler la modification", "annuler le televersement", "annuler l importation", "annuler la reponse", "annuler la selection",
  "suche abbrechen", "bearbeitung abbrechen", "hochladen abbrechen", "upload abbrechen", "antwort abbrechen", "auswahl abbrechen",
  "annulla ricerca", "annulla modifica", "annulla caricamento", "annulla risposta", "annulla selezione",
  "zoeken annuleren", "bewerken annuleren", "uploaden annuleren", "antwoord annuleren", "selectie annuleren",
  "avbryt sokning", "avbryt redigering", "avbryt uppladdning", "avbryt svar", "avbryt markering",
]);
const phrase = (s: string) => plain(s).split(/[^\p{L}\p{N}]+/u).filter(Boolean).join(" ");
const cancels = (e: ElementInfo) => names(e).some((s) => {
  const said = phrase(s).split(" ");
  return said.length > 1 && said.some((w) => CANCEL.test(w));
});
// These labels are judged by their own rules, not by their words: "Cancel reply" sends nothing, and
// "Close message" messages nobody.
const stops = (s: string) => CANCEL_ONLY.has(phrase(s)) || CLOSES_BOX.test(plain(s));
const stopsOnly = (e: ElementInfo) => names(e).some(stops) && names(e).every((s) => stops(s) || CLOSES.has(plain(s)));
const popupButton = (e: Element) => e.dialog !== undefined && !NOT_BUTTON.has(e.role) && !onlyCloses(e);
function withDialog(snapshot: string | undefined, ref: string, e: ElementInfo): Element {
  const dialog = dialogAround(snapshot, ref);
  return dialog ? { ...e, dialog } : e;
}

// vc-t6-32-M1: after the agent typed into a form field on a page, a control that can submit it asks,
// whatever its label: any button, and a link that reads like the next step.
const SUBMIT_ROLES = new Set(["button", "menuitem"]);
const NEXT_STEP = /\b(continue|next|ok|okay|go|done|proceed|weiter|suivant|continuer|siguiente|continuar|avanti|continua|volgende|verder)\b/;
const UNKNOWN_PAGE = -1;
// A letter in any script but Latin (after folding, accented and full-width Latin is plain Latin).
const OTHER_SCRIPT = /(?![\p{Script=Latin}])\p{L}/u;
const typedOn = (ctx: Ctx, page: unknown) => ctx.typed.has(UNKNOWN_PAGE) || (Number.isInteger(page) && ctx.typed.has(page as number));

/**
 * Records that an allowed call typed into a form field, so a later click, check, select or Enter on that
 * page asks. Decision 83 (5) as the CoS clarified it: a search field doesn't arm it (on a page the user
 * chose, a search goes to that site; on any other page, typing already asks).
 */
export function noteTyped(tool: string, input: Record<string, unknown>, view: View, ctx: Ctx): void {
  const t = tool.startsWith(BROWSEROS) ? tool.slice(BROWSEROS.length) : tool;
  const kind = t === "act" ? text(input.kind).toLowerCase() : t;
  if (kind !== "fill" && kind !== "type") return;
  // d340: typed text went to whatever had the focus, a filled value into the named field.
  const e = resolveElement(view.snapshot, (kind === "type" ? focusOn(input, view, ctx) : refOf(input)) ?? "");
  if (e && isSearchField(e)) return;
  ctx.typed.add(Number.isInteger(input.page) ? (input.page as number) : UNKNOWN_PAGE);
}

/**
 * What an allowed browser call leaves for later verdicts (decision 83): typing on the page, a hop to a
 * host the user didn't give or name (8), the Allow on the many-hosts ask, and an http address upgraded
 * to https (10), so a retry of it asks.
 */
export function noteAllowed(tool: string, input: Record<string, unknown>, verdict: Verdict, view: View, ctx: Ctx): void {
  noteTyped(tool, input, view, ctx);
  if (verdict.rule === RULE.many) ctx.manyOk = true;
  if (verdict.rule === RULE.landed) ctx.tripped = false;
  const t = tool.startsWith(BROWSEROS) ? tool.slice(BROWSEROS.length) : tool;
  if (NAVIGATES.has(t) || (t === "tabs" && text(input.action).toLowerCase() === "new")) {
    if (typeof input.url !== "string") return;
    if (isFileUrl(input.url)) ctx.file = true;
    if (verdict.url) ctx.upgraded.add(href(input.url) ?? input.url);
    // Decision 83.8: a link from a results page, opened byte for byte, confirms its site's hint.
    if ((view.links ?? []).includes(input.url) && topicResults(linksOrigin(view.linkText))) confirmHint(input.url, ctx);
    if (unnamedHop(verdict.url ?? input.url, ctx)) ctx.hops++;
    return;
  }
  if (!PAGE_ACTIONS.has(t)) return;
  // Decision 83.8: a click on a results page's link (resolved from read {links}) confirms its site's hint.
  const clickRef = clickedRef(t, input, view, ctx);
  if (clickRef !== undefined && topicResults(pageUrl(view)?.href)) {
    const target = resolveElement(view.snapshot, clickRef)?.role === "link" ? linkTarget(view, clickRef) : undefined;
    if (target !== undefined) confirmHint(target, ctx);
  }
  // Decision 83.5: every action on a page the user didn't name counts.
  if (unnamedPage(view, ctx)) {
    ctx.hops++;
    return;
  }
  // Decision 83 (9): a link click on a named page counts when it leads to an unnamed or unknown host.
  if (clickRef === undefined || resolveElement(view.snapshot, clickRef)?.role !== "link") return;
  const target = linkTarget(view, clickRef);
  if (target === undefined || unnamedHop(target, ctx)) ctx.hops++;
}

// Pages where any change is an account, settings, permission or money change (by host label or path segment).
const ACCOUNT_HOST = /^(accounts?|login|signin|auth|myaccount|id|sso|admin)\./i;
const MONEY_HOST = /^(pay|payments?|billing|checkout|wallet)\.|(^|\.)paypal\.com$|(^|\.)stripe\.com$/i;
const ACCOUNT_PATH = /\/(settings?|account|accounts|preferences|prefs|security|privacy|profile|permissions?|admin|oauth2?|authorize|consent|login|signin|sign-in|signup|sign-up|register|password|2fa|mfa|connections|integrations|apps)(\/|$|\?|#)/i;
const MONEY_PATH = /\/(checkout|cart|basket|billing|payment|payments|pay|subscribe|subscription|subscriptions|order|orders|purchase|donate)(\/|$|\?|#)/i;

function pageRule(url: URL): string | undefined {
  const host = url.hostname.toLowerCase();
  if (MONEY_HOST.test(host) || MONEY_PATH.test(url.pathname)) return RULE.money;
  if (ACCOUNT_HOST.test(host) || ACCOUNT_PATH.test(url.pathname)) return RULE.account;
  return undefined;
}

// Amendment 2: editors that autosave an existing document as it is typed.
const EDITOR_HOST =
  /(^|\.)(docs\.google\.com|notion\.so|notion\.site|office\.com|office\.live\.com|officeapps\.live\.com|onedrive\.live\.com|sharepoint\.com|paper\.dropbox\.com|coda\.io|quip\.com|evernote\.com|airtable\.com|overleaf\.com|figma\.com|craft\.do|dynalist\.io|workflowy\.com)$/i;
const TYPING_ROLES = new Set(["textbox", "searchbox", "combobox", "spinbutton", "textarea"]);
// Fields whose value is a secret or card details: those ask whatever the page.
const SECRET_FIELD = /\b(password|passcode|one-time|otp|verification code|security code)\b/i;
const CARD_FIELD = /\b(card number|cvc|cvv|expiry|expiration)\b/i;

// d331: keys get a short free list, and everything else asks. Enter and Space click a button, a link or a
// checkbox; in a text field keys type; arrows on a dropdown, radio or slider change a field.
const NAV = new Set(["arrowup", "arrowdown", "arrowleft", "arrowright", "pageup", "pagedown", "home", "end"]);
const CONTROL_FREE = new Set(["a", "c", "f"]);
const CLICKED_BY_KEY = new Set(["button", "link", "checkbox"]);
const CHANGED_BY_ARROW = new Set(["combobox", "listbox", "option", "radio", "radiogroup", "slider", "spinbutton"]);
export const PRESS_KINDS = ["press", "press_key", "key"];
// d342: the fields BrowserOS's act uses, by kind. It ignores the rest, so the gate and the card read no
// other, and a call that carries one is refused. d342.test.ts holds this to the schema's kinds and fields.
export const ACT_FIELDS = new Map<string, readonly string[]>([
  ["click", ["ref"]], ["click_at", ["x", "y"]], ["type", ["text", "ref"]], ["type_at", ["text", "x", "y"]],
  ["fill", ["ref", "value", "fields"]], ["press", ["key", "ref"]], ["hover", ["ref"]], ["hover_at", ["x", "y"]],
  ["focus", ["ref"]], ["check", ["ref"]], ["uncheck", ["ref"]], ["select", ["ref", "value"]], ["scroll", ["ref"]],
  ["drag", ["ref", "targetRef"]], ["drag_at", ["startX", "startY", "endX", "endY"]],
]);
// Fields any kind may carry: none of them is content or a target.
export const ACT_ALWAYS = new Set(["page", "kind", "session", "diff", "clear", "button", "clickCount", "direction", "amount"]);
// The other names the gate takes for a kind.
const ACT_ALIAS = new Map([["dblclick", "click"], ["doubleclick", "click"], ["press_key", "press"], ["key", "press"]]);
function actRow(tool: string, input: Record<string, unknown>): readonly string[] | undefined {
  if (tool !== `${BROWSEROS}act`) return undefined;
  const kind = text(input.kind).toLowerCase();
  return ACT_FIELDS.get(ACT_ALIAS.get(kind) ?? kind);
}
const blank = (v: unknown) => v === undefined || v === null || v === "" || (typeof v === "object" && Object.keys(v).length === 0);
/** What an act call that carries a field its kind doesn't use is told; else undefined. */
export function actProblem(tool: string, input: Record<string, unknown>): string | undefined {
  const row = actRow(tool, input);
  const extra = row ? Object.keys(input).filter((k) => !ACT_ALWAYS.has(k) && !row.includes(k) && !blank(input[k])) : [];
  if (extra.length === 0) return undefined;
  return `act kind=${text(input.kind)} uses only ${row!.join(", ")}. Leave out ${extra.join(", ")} and send the call again.`;
}
/** An act call with only what its kind uses; any other call as it is. */
export function usedFields(tool: string, input: Record<string, unknown>): Record<string, unknown> {
  const row = actRow(tool, input);
  return row ? Object.fromEntries(Object.entries(input).filter(([k]) => ACT_ALWAYS.has(k) || row.includes(k))) : input;
}
const KEY_NAMES: Record<string, string> = {
  ctrl: "control", cmd: "meta", command: "meta", win: "meta", windows: "meta", super: "meta", os: "meta", option: "alt", altgr: "alt",
  return: "enter", numpadenter: "enter", "\n": "enter", "\r": "enter", "\r\n": "enter", esc: "escape", del: "delete", spacebar: "space", " ": "space",
  up: "arrowup", down: "arrowdown", left: "arrowleft", right: "arrowright",
};
// A chord as its held modifiers and its key, one spelling each. "+" and " " are keys too.
function chordOf(key: string): { mods: string; base: string } {
  // A space or a line break after "+" is the key itself.
  const raw = /^\s+$/.test(key) ? key : key.replace(/^\s+/, "").replace(/(?<![+\s])\s+$/, "");
  const plus = raw === "+" || raw.endsWith("++");
  const parts = plus ? [...raw.slice(0, -1).split("+").filter(Boolean), "+"] : raw.split("+");
  const names = parts.map((p) => KEY_NAMES[p.toLowerCase()] ?? KEY_NAMES[p.trim().toLowerCase()] ?? p.trim().toLowerCase());
  const base = names.pop() as string;
  return { mods: [...new Set(names)].sort().join("+"), base };
}
const activates = (key: string) => ["enter", "space"].includes(chordOf(key).base);
// The key, with any modifiers a call gives in their own field.
const pressedKey = (input: Record<string, unknown>) =>
  [...[input.modifiers].flat(), text(input.key) || text(input.text) || text(input.value)].filter((p) => typeof p === "string" && p !== "").join("+");
const isSearchField = (e: ElementInfo) => e.role === "searchbox" || ((e.role === "combobox" || e.role === "textbox") && /^search\b|\bsearch$/.test(fold(e.name.trim())));

// The focused element, from the snapshot's own marks (outside any quoted page text): "[focused]" or "[active]".
const QUOTED = /"(?:[^"\\]|\\.)*"/g;
// d340: BrowserOS's snapshot prints no focus mark, and act type and act press ignore ref. So the gate
// keeps its own record of the focus: the ref of the last act click, focus or fill that succeeded, per
// session and page. Known limit: a page that moves the focus by script right after a click isn't seen.
export type Focus = { ref: string; url?: string };
const SETS_FOCUS = new Set(["click", "focus", "fill"]);
const LOOKS_ONLY = /^(snapshot|read|grep|diff|screenshot|pdf|wait|wait_for)$|^(take|get|list|search|discover)_/;
const MARKED = /\[(focused|active)\]/;
const pageKey = (input: Record<string, unknown>) => (Number.isInteger(input.page) ? String(input.page) : "");
const focusKey = (input: Record<string, unknown>) => `${typeof input.session === "string" ? input.session : ""}|${pageKey(input)}`;

// An allowed call: any that may move the focus drops the record; a click, focus or fill holds its ref
// until its result says it worked. A call with no page may act on any.
export function noteFocus(tool: string, input: Record<string, unknown>, id: string, view: View, ctx: Ctx): void {
  if (!tool.startsWith(BROWSEROS)) return;
  const t = tool.slice(BROWSEROS.length);
  const kind = t === "act" ? text(input.kind).toLowerCase() : t;
  // Looking moves nothing, and typing leaves the focus where it was.
  if (LOOKS_ONLY.test(t) || ["list", "active"].includes(text(input.action).toLowerCase()) || kind === "type") return;
  const page = pageKey(input);
  for (const records of [ctx.focus, ctx.focusing]) {
    for (const [at, held] of [...(records ?? [])]) {
      const key = "key" in held ? (held.key as string) : at;
      const on = key.slice(key.lastIndexOf("|") + 1);
      if (!page || !on || on === page) records!.delete(at);
    }
  }
  const ref = refOf(input);
  if (SETS_FOCUS.has(kind) && ref !== undefined && !(kind === "fill" && Array.isArray(input.fields)))
    (ctx.focusing ??= new Map()).set(id, { key: focusKey(input), ref, url: view.url });
}
export function focusResult(ctx: Ctx, id: string, failed: boolean): void {
  const held = ctx.focusing?.get(id);
  if (!held) return;
  ctx.focusing!.delete(id);
  if (!failed) (ctx.focus ??= new Map()).set(held.key, { ref: held.ref, url: held.url });
}
// The focused element's ref, as far as the gate knows it in its fresh look; else undefined. A new
// address or a ref that no longer resolves drops the record.
export function focusOn(input: Record<string, unknown>, view: View, ctx: Ctx): string | undefined {
  const key = focusKey(input);
  const held = ctx.focus?.get(key);
  if (!held || !view.snapshot) return undefined;
  if ((view.url !== undefined && view.url !== held.url) || !resolveElement(view.snapshot, held.ref)) {
    ctx.focus!.delete(key);
    return undefined;
  }
  // A build that does print a mark, on something else, is believed by neither.
  const disagrees = view.snapshot.split(/\r?\n/).some((l) => MARKED.test(l.replace(QUOTED, '""')) && refIn(l) !== held.ref);
  return disagrees ? undefined : held.ref;
}
function refIn(line: string): string | undefined {
  return /\[ref=([^\]]+)\]/.exec(line.replace(QUOTED, '""'))?.[1] ?? /^\s*-?\s*\[(\d+)\]/.exec(line)?.[1];
}
// d331: the page's own body has the focus: the one mark is on a top line, which no frame or host holds.
function bodyFocused(snapshot: string | undefined): boolean {
  const marked = (snapshot ?? "").split(/\r?\n/).filter((l) => /\[(focused|active)\]/.test(l.replace(QUOTED, '""')));
  return marked.length === 1 && /^(?:- )?(?:\[\d+\] )?(RootWebArea|WebArea|document)\b/.test(marked[0]);
}
/** d328: the popup a browser call acts in (its element's, else the focused one's), for the card. */
export function popupOf(ref: string | undefined, snapshot: string | undefined): DialogInfo | undefined {
  return ref === undefined ? undefined : dialogAround(snapshot, ref);
}

// vb-eg-pageurl-M1, d238: only the browser's tab list names a page. The page writes its own snapshot text,
// so a "Page URL:" line there never names it, and one that differs from the list makes the site unknown.
function pageUrl(view: View): URL | undefined {
  const said = pageFromSnapshot(view.snapshot)?.url;
  try {
    if (!view.url || (said !== undefined && new URL(said).href !== new URL(view.url).href)) return undefined;
    return new URL(view.url);
  } catch {
    return undefined;
  }
}

function element(view: View, ref: string | undefined): ElementInfo | undefined {
  if (ref === undefined) return undefined;
  const e = resolveElement(view.snapshot, ref);
  // A control with no name or label can't be told apart from Send.
  if (!e || (!e.name.trim() && !e.label?.trim())) return undefined;
  return withDialog(view.snapshot, ref, e);
}

// Decision 83 (4): whether typing into `e` on the page at `url` asks: anywhere but a site the user gave
// or named (never a user-content host or a redirector), or a search field on decision 74's engine list.
function typingAsks(url: URL | undefined, e: ElementInfo | undefined, ctx: Ctx, page?: unknown): boolean {
  if (!url) return true;
  if (ownDraftDoc(url, page, ctx)) return false;
  const host = normHost(url.hostname);
  if (!isUserContent(host) && !isRedirectPath(url) && !isLocalHost(host) && namedSite(host, ctx)) return false;
  return !(SEARCH[host] && e && isSearchField(e));
}
// The CoS's ruling on 83: a Google document, sheet or slides deck this job created itself (its id, from
// the page its own "new document" action landed on) is the job's own; any other Docs page asks.
const DOC_PATH = /^\/(document|spreadsheets|presentation)\/(?:u\/\d+\/)?d\/([^/]+)/;
export function docIdOf(raw: string): string | undefined {
  try {
    const u = new URL(raw);
    return normHost(u.hostname) === "docs.google.com" ? DOC_PATH.exec(u.pathname)?.[2] : undefined;
  } catch {
    return undefined;
  }
}
function ownDraftDoc(url: URL, page: unknown, ctx: Ctx): boolean {
  const id = docIdOf(url.href);
  return id !== undefined && Number.isInteger(page) && ctx.draftDocs.get(page as number) === id;
}
/** A click on `ref`: its words, its popup, its page, and where a link leads. */
function clickOn(ref: string | undefined, view: View, ctx: Ctx, page: unknown): Verdict {
  const e = element(view, ref);
  return followLink(e, ref, view, ctx, clicking(e, view, typedOn(ctx, page)));
}

// A key, on the element the gate knows to have the focus.
const keying = (input: Record<string, unknown>, view: View, ctx: Ctx): Verdict => {
  const on = focusOn(input, view, ctx);
  return pressing(pressedKey(input), view, on, ctx, input.page, ctx.focus?.has(focusKey(input)) ?? false);
};
function pressing(key: string, view: View, ref: string | undefined, ctx: Ctx, page: unknown, held: boolean): Verdict {
  const { mods, base } = chordOf(key);
  const bare = mods === "";
  const plain = bare || mods === "shift";
  const on = ref === undefined ? undefined : resolveElement(view.snapshot, ref);
  const role = on?.role ?? "";
  // Where typing asks (decision 83), that is the reason to give.
  const asks = (rule: string) => ask(typingAsks(pageUrl(view), on, ctx, page) ? RULE.unnamedTyping : rule);
  // What changing the focused field would ask, by the rules for a select or a check.
  const changing = () => clicking(element(view, ref), view, typedOn(ctx, page));
  if ((base === "tab" && plain) || (base === "escape" && bare) || (mods === "control" && CONTROL_FREE.has(base))) return free(RULE.typing);
  if (NAV.has(base) && bare) {
    const change = CHANGED_BY_ARROW.has(role) ? changing() : undefined;
    return change?.kind === "ask" ? change : free(RULE.typing);
  }
  // In a text field: typing and selecting, erasing, and Enter by decision 83's rules.
  const erases = base === "delete" || base === "backspace";
  const types = [...base].length === 1 || base === "space" || base === "enter" || NAV.has(base);
  if (on && TYPING_ROLES.has(role) && ((plain && types) || (bare && erases))) {
    // Decision 83 (5): after typing into a form field on this page, Enter is a submit.
    if (base === "enter" && typedOn(ctx, page)) return ask(RULE.submit);
    // A dropdown is a combobox too, and a letter picks a value in it.
    const change = role === "combobox" && base !== "enter" ? changing() : undefined;
    if (change?.kind === "ask") return change;
    if (typingAsks(pageUrl(view), on, ctx, page)) return ask(RULE.unnamedTyping);
    if (base !== "enter") return free(RULE.typing);
    return isSearchField(on) ? free(RULE.typing) : ask(RULE.submit);
  }
  if (bare && (base === "enter" || base === "space")) {
    // Space scrolls the page's own body, unless a popup is open.
    if (base === "space" && !held && bodyFocused(view.snapshot) && !hasPopup(view.snapshot)) return free(RULE.typing);
    // A key that clicks is judged as the click, by the same function.
    if (on) {
      const clicked = clickOn(ref, view, ctx, page);
      if (clicked.kind === "ask" || CLICKED_BY_KEY.has(role)) return clicked;
    }
    return asks(base === "enter" ? RULE.submit : RULE.unknownAction);
  }
  // d326 (e): an erasing key anywhere else can delete things.
  if (erases) return ask(RULE.deletes);
  // Everything else asks: a chord, a key outside a text field, a key with no place on the free list.
  return asks(base === "enter" ? RULE.submit : RULE.unknownAction);
}

function clicking(e: ElementInfo | undefined, view: View, typed = false): Verdict {
  if (!e) return ask(RULE.unknown);
  const said = stopsOnly(e) ? undefined : (wordsRule(e) ?? (cancels(e) ? RULE.deletes : undefined));
  if (said) return ask(said);
  // vc-t6-32-M1 and decision 83 (5): after typing on this page, any click, check or select can send it.
  if (typed) return ask(RULE.submit);
  if (agrees(e) || popupButton(e)) return ask(RULE.confirms);
  // vc-t6-32-L3: a button labelled in a script the word lists don't cover can't be told from Send.
  if (SUBMIT_ROLES.has(e.role) && OTHER_SCRIPT.test(fold(`${e.name} ${e.label ?? ""}`))) return ask(RULE.unknown);
  const url = pageUrl(view);
  if (!url) return ask(RULE.unknownPage);
  const where = pageRule(url);
  return where ? ask(where) : free(RULE.click);
}

function typing(e: ElementInfo | undefined, text: string, page: unknown, view: View, ctx: Ctx): Verdict {
  if (!e) return ask(RULE.unknown);
  const field = fold(`${e.name} ${e.label ?? ""}`);
  if (SECRET_FIELD.test(field)) return ask(RULE.account);
  if (CARD_FIELD.test(field)) return ask(RULE.money);
  if (/[\r\n]/.test(text) && !isSearchField(e)) return ask(RULE.submit);
  const url = pageUrl(view);
  if (!url) return ask(RULE.unknownPage);
  const where = pageRule(url);
  if (where) return ask(where);
  // Decision 83 (4): a page can send what is typed as it is typed, so typing is free only on a site the
  // user gave or named (never a user-content host), or into a search field on decision 74's engine list.
  if (typingAsks(url, e, ctx, page)) return ask(RULE.unnamedTyping);
  const draft = ownDraftDoc(url, page, ctx) || (Number.isInteger(page) && ctx.drafts.has(page as number));
  if (!draft && (!TYPING_ROLES.has(e.role) || EDITOR_HOST.test(url.hostname))) return ask(RULE.document);
  return free(RULE.typing);
}

// d340: typing goes into whatever has the focus, so it is sent only when that is a text field the gate
// knows of, and the ref, if the call gives one, names it. Otherwise it is refused: the agent can fill.
function typingInto(input: Record<string, unknown>, view: View, ctx: Ctx): Verdict {
  const focus = focusOn(input, view, ctx);
  const ref = refOf(input);
  const field = focus === undefined ? undefined : resolveElement(view.snapshot, focus);
  if (!field || !TYPING_ROLES.has(field.role) || (ref !== undefined && ref !== focus)) return { kind: "refuse", rule: RULE.unknown };
  return typing(element(view, focus), text(input.text) || text(input.value), input.page, view, ctx);
}

// d339: a drag acts where it drops, so both ends are judged; a drop on an archive takes the item away too.
const ARCHIVE = /\b(archiv(e|ed|es|o|ar|er|ieren|io|ia)?|arquivar|arquivo|archief|archiveren)\b/i;
function dragging(from: ElementInfo | undefined, to: ElementInfo | undefined, view: View, ctx: Ctx, page: unknown): Verdict {
  if (!from || !to) return ask(RULE.unknown);
  // The CoS's L2 on 83.9: a drag after typing asks, like a click.
  const typed = typedOn(ctx, page);
  const taken = clicking(from, view, typed);
  if (taken.kind === "ask") return taken;
  if (ARCHIVE.test(`${to.name} ${to.label ?? ""}`)) return ask(RULE.deletes);
  return clicking(to, view, typed);
}

// vc-t6-32-H1: an agent-built URL can carry the user's data off the machine in its host, path, query
// or fragment. It opens on its own only when the user typed it, the user named its host, or the page
// itself offers it as a link; anything else asks.
// Decision 82 (a): the registrable domain from the real Public Suffix List (tldts), private suffixes
// on, so github.io, appspot.com, web.app and the like are suffixes and evil.github.io is its own site.
// The site's name is the label left of that suffix (wikipedia in en.wikipedia.org, bbc in
// www.bbc.co.uk); icann is the ICANN suffix Guard A checks,
// empty for a site on a private suffix (octo.github.io), which a name alone never frees.
export function siteOf(host: string): { domain: string; name: string; icann: string } | undefined {
  const h = normHost(host);
  const own = parse(h, { allowPrivateDomains: true });
  if (!own.domain || !own.domainWithoutSuffix || own.isIp) return undefined;
  const icann = own.isIcann ? (own.publicSuffix ?? "") : "";
  return { domain: own.domain, name: own.domainWithoutSuffix.split(".").pop() ?? "", icann };
}
// Decision 82 (c): hosts that serve what anyone uploads or writes (forms, scripts, files, buckets). They
// always ask, even under a site the user named and even when the user named the host; only a URL the
// user typed in full opens on its own. Each entry covers the host and its subdomains; test/policy.test.ts
// has a test per entry.
export const USER_CONTENT_HOSTS: readonly string[] = [
  // Google
  "script.google.com", "sites.google.com", "docs.google.com", "forms.google.com", "drive.google.com",
  "drive.usercontent.google.com", "colab.research.google.com", "colab.google", "storage.googleapis.com",
  "firebasestorage.googleapis.com", "googleusercontent.com",
  // GitHub
  "gist.github.com", "raw.github.com", "githubusercontent.com", "codeload.github.com",
  // Microsoft
  "forms.office.com", "forms.microsoft.com", "onedrive.live.com", "1drv.ms", "sharepoint.com",
  // Dropbox
  "dropboxusercontent.com",
  // Object storage
  "blob.core.windows.net", "web.core.windows.net",
  // Decision 83 (2): redirectors and proxies that send the browser, or fetch, anywhere a URL says.
  "translate.google.com", "translate.goog", "l.facebook.com", "lm.facebook.com", "l.instagram.com",
  "l.messenger.com", "out.reddit.com", "t.co", "lnkd.in",
  // Decision 83 (2): blogs anyone can start, which the PSL doesn't list as suffixes ("*." = subdomains
  // other than www only; the bare site and www stay the named site).
  "*.tumblr.com", "*.substack.com",
  // The CoS's ruling on 83: Notion's public pages (a named notion.so stays the user's own).
  "notion.site",
];
// Decision 83 (2): redirector paths on sites the user may name. "google.*" is Google on any ICANN
// ending (google.com, google.co.uk); a path ending in "/" is a prefix. test/policy.test.ts has a test per entry.
export const REDIRECT_PATHS: readonly (readonly [string, string])[] = [
  ["google.*", "/url"],
  ["google.*", "/amp/"],
  ["youtube.com", "/redirect"],
  // VB's SB-L1: YouTube's attribution link forwards to its u= address.
  ["youtube.com", "/attribution_link"],
  ["bing.com", "/ck/"],
  ["duckduckgo.com", "/l/"],
];
const onHost = (h: string, entry: string) => h === entry || h.endsWith(`.${entry}`);
export function isRedirectPath(u: URL): boolean {
  const h = normHost(u.hostname);
  const path = u.pathname.toLowerCase();
  return REDIRECT_PATHS.some(([host, p]) => {
    const site = host === "google.*" ? siteOf(h)?.name === "google" && siteOf(h)?.icann !== "" : onHost(h, host);
    return site && (p.endsWith("/") ? path.startsWith(p) : path === p || path.startsWith(`${p}/`));
  });
}
// Object storage by label: an s3 label (s3, s3-eu-west-1, bucket-s3), or a label with storage or bucket in it.
const STORAGE_LABEL = /(^|-)s3(-|$)|storage|bucket/;
// Decision 83.4: a host as the lists match it: lower case, no trailing dot, punycode, no IPv6 brackets.
export function normHost(host: string): string {
  const h = host.toLowerCase().replace(/\.+$/, "");
  if (h.startsWith("[")) return h;
  return domainToASCII(h) || h;
}
// Decision 83.1: an address on the user's own machine or network. new URL writes decimal, octal and hex
// IPv4 forms as dotted ones, so any IP literal is caught here.
const LOCAL_ENDINGS = ["localhost", "local", "internal", "lan", "home.arpa"];
export function isLocalHost(host: string): boolean {
  const h = normHost(host);
  if (h.startsWith("[") || /^\d+\.\d+\.\d+\.\d+$/.test(h) || parse(h).isIp) return true;
  return LOCAL_ENDINGS.some((e) => h === e || h.endsWith(`.${e}`));
}
export function isUserContent(host: string): boolean {
  const h = normHost(host);
  const listed = USER_CONTENT_HOSTS.some((e) => (e.startsWith("*.") ? h.endsWith(e.slice(1)) && h !== `www${e.slice(1)}` : onHost(h, e)));
  return listed || h.split(".").some((l) => STORAGE_LABEL.test(l));
}
// Decision 82 (d), with decision 83 (3): a URL that could carry the user's data out: path, query and
// fragment over 100 characters together (a search keeps decision 74's own limits), or anything
// secret-looking in them (checked as sent and percent-decoded).
export const MAX_QUERY = 100;
// A key prefix (or a JWT's eyJ) at the start of a token, followed by 16 or more token characters with a digit.
const KEY_PREFIX = /(^|[^A-Za-z0-9])(sk-|ghp_|gho_|github_pat_|xox|AKIA|AIza|eyJ)(?=[A-Za-z0-9_-]{16,})[A-Za-z0-9_-]*\d/;
const HEX_RUN = /[0-9a-f]{32,}/gi;
const B64_RUN = /[A-Za-z0-9+/_=-]{32,}/g;
const charClass = (c: string | undefined) => (c === undefined ? 0 : /[a-z]/.test(c) ? 1 : /[A-Z]/.test(c) ? 2 : /[0-9]/.test(c) ? 3 : 0);
// Random base64 switches between lower case, upper case and digits at most characters; words, slugs
// and paths (List_of_countries_in_2020) hardly ever do. Separators (+ / _ - =) don't count.
function looksBase64(run: string): boolean {
  let switches = 0;
  let alnum = 0;
  for (let i = 0; i < run.length; i++) {
    const k = charClass(run[i]);
    if (!k) continue;
    alnum++;
    const prev = charClass(run[i - 1]);
    if (prev && prev !== k) switches++;
  }
  return alnum >= 32 && switches * 4 >= alnum;
}
export function looksSecret(text: string): boolean {
  if (KEY_PREFIX.test(text)) return true;
  if ((text.match(HEX_RUN) ?? []).some((r) => /\d/.test(r) && /[a-f]/i.test(r))) return true;
  return (text.match(B64_RUN) ?? []).some(looksBase64);
}
const decoded = (s: string) => {
  try {
    return decodeURIComponent(s);
  } catch {
    return s;
  }
};
function carriesPayload(u: URL, search: boolean): boolean {
  if (!search && u.pathname.length + u.search.length + u.hash.length > MAX_QUERY) return true;
  const parts = [u.pathname, u.search.slice(1), u.hash.slice(1), ...[...u.searchParams].flat()];
  return parts.some((p) => looksSecret(p) || looksSecret(decoded(p))) || carriesUrl(u, search);
}
// Decision 83.3: text percent-decoded up to 3 times, every stage kept.
function decodings(s: string): string[] {
  const out = [s];
  for (let i = 0; i < 3; i++) {
    const next = decoded(out[out.length - 1]);
    if (next === out[out.length - 1]) break;
    out.push(next);
  }
  return out;
}
// Reserved and local names: no public suffix, but a host all the same (and a local resolver sees them).
const RESERVED_TLD = new Set(["example", "test", "invalid", "localhost", "local", "internal", "lan", "onion", "arpa"]);
const IP_TEXT = /(^|[^0-9.])\d{1,3}(\.\d{1,3}){3}([^0-9.]|$)|\[[0-9a-f]*:[0-9a-f:.]*\]/i;
// Decision 83 (1) and 83.3: text that names a host: an IP literal, or a dotted name (scheme and slashes
// allowed in front, a path after) whose ending tldts knows, or a reserved or local one.
function hostLike(text: string): boolean {
  const t = text.trim().replace(/\\/g, "/");
  if (IP_TEXT.test(t)) return true;
  const host = t.replace(/^[a-z][a-z0-9+.-]*:/i, "").replace(/^\/+/, "").split(/[/?#\s]/)[0].replace(/^[^@]*@/, "").replace(/:\d+$/, "");
  if (!host.includes(".") || !/^[a-z0-9.-]+$/i.test(host)) return false;
  const p = parse(host, { allowPrivateDomains: true });
  if (p.isIcann === true || p.isPrivate === true) return !!p.domain;
  return RESERVED_TLD.has(host.toLowerCase().split(".").pop() ?? "");
}
// Decision 83 (1) and 83.3: a URL or a host inside the URL, for a redirector or proxy to send the browser
// to. In a query or fragment value: a scheme, "//", a backslash, or a host. In the path: a scheme, "//",
// ":/", a backslash, a host-like segment (a %2E dot included) or an IP literal. Each checked as sent and
// percent-decoded up to 3 times.
const SLASHES = /\/\/|%2f%2f|%3a%2f%2f|%5c/i;
const SCHEME_IN = /(^|[^a-z0-9+.-])(https?|ftp|wss?|file|data|javascript|mailto|blob):/i;
// VB's SB-L1: a host anywhere in a value, a nested query's schemeless one included (u=/redirect?q=evil.example).
const HOST_TOKENS = /[a-z0-9-]+(?:\.[a-z0-9-]+)+/gi;
const isAddressText = (s: string) => SLASHES.test(s) || SCHEME_IN.test(s) || /\\/.test(s);
const isUrlText = (s: string) => isAddressText(s) || hostLike(s) || (s.match(HOST_TOKENS) ?? []).some(hostLike);
// search: a query on decision 74's engine list. Its search term may name a site ("bbc.co.uk weather"):
// that goes to the engine, so only an address inside it (a scheme, "//", a backslash) asks (VB's note on SB-L1).
function carriesUrl(u: URL, search = false): boolean {
  if (SLASHES.test(u.search) || SLASHES.test(u.hash)) return true;
  const term = search ? u.searchParams.get("q") : null;
  const values = [...[...u.searchParams].flat(), u.hash.slice(1)];
  if (values.some((v) => decodings(v).some(v === term ? isAddressText : isUrlText))) return true;
  return decodings(u.pathname).some(
    (p) => /\/\/|:\/|:\\|\\/.test(p) || SCHEME_IN.test(p) || IP_TEXT.test(p) || p.split("/").some((seg) => seg.includes(".") && hostLike(seg)),
  );
}
// Decision 81 Guard A: the ICANN endings on which a name alone counts.
const NAMED_SUFFIXES = new Set(["com", "org", "net", "edu", "gov", "io"]);
const namedSuffix = (icann: string) => NAMED_SUFFIXES.has(icann);
// Decision 81 Guard B: the t10 common-word list, with plural and -ed/-ing forms (as the core's is_common),
// and decision 83 (7)'s words that turn up in most browse jobs.
export const BROWSE_WORDS: readonly string[] = [
  "search", "translate", "ferry", "flights", "recipe", "summary", "weather", "news", "map", "maps", "times",
  "price", "prices", "near", "best", "page", "site",
];
const COMMON = new Set([...COMMON_WORDS, ...BROWSE_WORDS]);
export function isCommonWord(word: string): boolean {
  const k = word.toLowerCase().replace(/^[^a-z0-9']+|[^a-z0-9']+$/g, "");
  if (!k) return false;
  return COMMON.has(k) || ["s", "es", "ed", "ing", "'s"].some((s) => k.endsWith(s) && k.length - s.length > 1 && COMMON.has(k.slice(0, -s.length)));
}

const href = (raw: string) => {
  try {
    return new URL(raw).href;
  } catch {
    return undefined;
  }
};
// Decision 74's carve-out: an agent-composed query to these search engines is reading. The list is
// code, never settable by a page: exact hosts, the search path only, https, no fragment, and a query of
// 200 characters at most. (BrowserOS's default search is one of these unless the user changed it.)
const SEARCH: Record<string, string[]> = {
  "www.google.com": ["/search"],
  "google.com": ["/search"],
  "www.bing.com": ["/search"],
  "bing.com": ["/search"],
  "duckduckgo.com": ["/"],
  "html.duckduckgo.com": ["/html", "/html/"],
};
// vc-t6-32-L4a: only these parameters; anything else (Google's btnI "I'm Feeling Lucky", a url=) asks.
const SEARCH_PARAMS = new Set(["q", "hl", "num", "start", "tbm", "first", "count", "ia", "kl"]);
export const MAX_SEARCH_QUERY = 200;
export function isSearch(u: URL): boolean {
  if (u.protocol !== "https:" || u.hash || u.username || u.password || u.port) return false;
  const paths = SEARCH[u.hostname.toLowerCase()];
  if (!paths || !paths.includes(u.pathname)) return false;
  const query = u.search.slice(1);
  if (query.length === 0 || query.length > MAX_SEARCH_QUERY) return false;
  if ([...u.searchParams.keys()].some((k) => !SEARCH_PARAMS.has(k))) return false;
  // A DuckDuckGo !bang redirects to another site with the query.
  // vc-t6-32-L5: so does its backslash ("I'm feeling ducky").
  return !/(^|\s)[!\\]/.test(u.searchParams.get("q") ?? "");
}

// Decision 83 (8): free hops to hosts the user didn't give or name, per job, before one ask.
export const MAX_HOPS = 20;
// d332: an address with one of these as a whole path segment, query name or value asks.
const ADDRESS_ASKS = new Map<string, string>(
  (
    [
      [RULE.account, ["logout", "log-out", "signout", "sign-out", "deactivate", "revoke"]],
      [RULE.deletes, ["unsubscribe", "delete", "remove", "cancel"]],
      [RULE.money, ["pay", "transfer", "withdraw"]],
      [RULE.confirms, ["confirm", "approve"]],
    ] as [string, string[]][]
  ).flatMap(([rule, words]) => words.map((w): [string, string] => [w, rule])),
);
// An address without its # part, http and https alike.
const sameAddress = (href: string) => href.split("#")[0].replace(/^https?:/, "");

export type PageLink = { to: string; name: string; from: string };
/** d332: a page's links and where each leads, from its snapshot and from read {format: "links"}. */
export function pageLinks(view: View): PageLink[] {
  // Without a page address, only full links count.
  const from = pageUrl(view)?.href ?? linksOrigin(view.linkText) ?? "";
  const lines = view.snapshot?.split(/\r?\n/) ?? [];
  const indent = (l: string) => l.length - l.trimStart().length;
  const shown = lines.flatMap((line, i) => {
    const ref = /^\s*(?:- )?(?:\[\d+\] )?link\b/.test(line) ? refIn(line) : undefined;
    if (ref === undefined) return [];
    let end = i + 1;
    while (end < lines.length && (!lines[end].trim() || indent(lines[end]) > indent(line))) end++;
    const own = lines.slice(i, end).join("\n");
    const e = resolveElement(own, ref);
    const url = hrefOf(own, ref);
    return e && url !== undefined ? [{ url, text: e.name.trim() || (e.label ?? "") }] : [];
  });
  return [...shown, ...linkPairs(view.linkText, from || undefined)].flatMap(({ url, text: name }) => {
    try {
      return [{ to: new URL(url, from || undefined).href, name: name.trim(), from }];
    } catch {
      return [];
    }
  });
}

// d332: opening an address is judged by the links that point to it, through the click function, then by
// its own words. A redirect is not followed: where it ends up is not known before it is opened.
function opening(u: URL, typed: boolean, view: View, ctx: Ctx): Verdict | undefined {
  const there = sameAddress(u.href);
  const links = [...pageLinks(view), ...(ctx.read ?? [])].filter((l) => sameAddress(l.to) === there);
  const named = links.filter((l) => l.name);
  for (const l of named) {
    const v = clicking({ role: "link", name: l.name }, { url: l.from }, typed);
    if (v.kind === "ask") return v;
  }
  // A link with no name can't be judged, as a click on it can't.
  if (links.length > 0 && named.length === 0) return ask(RULE.unknown);
  const words = [...u.pathname.split("/").map(decoded), ...[...u.searchParams].flat()];
  const rule = words.map((w) => ADDRESS_ASKS.get(w.toLowerCase())).find((r) => r !== undefined);
  return rule === undefined ? undefined : ask(rule);
}

const NAVIGATES = new Set(["navigate", "navigate_page", "new_page", "new_hidden_page"]);
const CLICKS = ["click", "dblclick", "doubleclick"];

function navigating(input: Record<string, unknown>, ctx: Ctx, view: View): Verdict {
  if (input.url === undefined && typeof input.action === "string" && ["back", "forward", "reload"].includes(input.action)) {
    // d233: back and forward return what the history holds. A tab the job didn't open may hold a file
    // there, and once the job has opened one, going back to it would reuse that yes.
    const known = Number.isInteger(input.page) && ctx.opened.tabs.has(input.page as number) && !ctx.file;
    return input.action === "reload" || known ? free(RULE.open) : ask(RULE.unknownPage);
  }
  if (typeof input.url !== "string") return ask(RULE.unknownAction);
  let u: URL;
  try {
    u = new URL(input.url);
  } catch {
    return ask(RULE.unknownAction);
  }
  if (u.protocol !== "https:" && u.protocol !== "http:") return ask(RULE.outside);
  // Decision 83.1: a local or private address always asks, whoever offers it.
  if (isLocalHost(u.hostname)) return ask(RULE.local);
  // A URL the user typed in full is theirs, query and all (plain http included).
  if (ctx.urls.has(input.url) || [...ctx.urls].some((x) => href(x) === u.href)) return free(RULE.open);
  const said = opening(u, typedOn(ctx, input.page), view, ctx);
  if (said) return said;
  // Decision 83 (10): on a site the user named, http opens as https; a retry of an upgraded address
  // means the upgrade failed, so it asks.
  const http = u.protocol === "http:";
  if (http && ctx.upgraded.has(u.href)) return ask(RULE.insecure);
  const w = new URL(u.href);
  if (http) w.protocol = "https:";
  // Decision 82 (c) and 83 (2): user-content hosts, redirectors and proxies ask, named or not.
  if (isUserContent(w.hostname) || isRedirectPath(w)) return ask(RULE.link);
  // Decision 83 (3), VB's L2: an engine's search path gets decision 74's carve-out, named or not.
  const engine = SEARCH[normHost(w.hostname)]?.includes(w.pathname) ?? false;
  const named = !engine && namedSite(w.hostname, ctx);
  const offered = !engine && !named && (view.links ?? []).some((l) => href(l) === u.href);
  // Plain http is upgraded only on a site the user named; elsewhere it asks (decision 74 needs https).
  const ok = (engine ? isSearch(w) : named || offered) && (!http || offered || named || namedSite(w.hostname, ctx));
  // Decision 82 (d) and 83 (1, 3), with 83.7: the payload checks are for addresses the agent composed;
  // a link the page offers, opened byte for byte, can't carry the agent's data (the budget covers which).
  const verbatim = (view.links ?? []).includes(input.url);
  if (!ok || (!verbatim && carriesPayload(offered ? u : w, engine))) return ask(RULE.link);
  // Decision 83 (8): a link the page offers, to a host the user didn't name, counts toward the job's 20.
  // Decision 83.10 (ii): a site given only by a confirmed hint counts toward the 20 as well.
  if ((offered || (named && !namedSite(w.hostname, ctx, true))) && ctx.hops >= MAX_HOPS && !ctx.manyOk) return ask(RULE.many);
  const verdict = engine ? free(RULE.read) : free(RULE.open);
  return http && !offered ? { ...verdict, url: w.href } : verdict;
}

// Decisions 81 (asked as 80), 82 (b) and 83 (6): a site the user gave or named. Its registrable domain
// is one the job or a shortcut names in full, or its name is one the job uses as a site (namedWords in
// gate.ts) on the usual endings (Guard A) and not a common word (Guard B). www and its own subdomains
// count; user-content hosts and redirectors are asked before this.
// budget: decision 83.10 (ii), only what is given outright (full domains, the well-known list), not a
// confirmed hint, so the hint's site still counts toward the 20.
export function namedSite(host: string, ctx: Ctx, budget = false): boolean {
  const h = normHost(host);
  if (ctx.origins.has(h)) return true;
  const site = siteOf(h);
  if (!site) return false;
  if ([...ctx.domains, ...ctx.origins].some((d) => siteOf(d)?.domain === site.domain)) return true;
  // B2 (a): a full address was given for this name, so another domain of the same name is not it.
  if ([...ctx.domains, ...ctx.origins].some((d) => siteOf(d)?.name === site.name)) return false;
  if (!namedSuffix(site.icann) || isCommonWord(site.name)) return false;
  // Decision 83.8: a well-known site the job names is given; a word named only by a phrase is a hint,
  // given once the agent reached its site from a search-engine results page.
  return ctx.words.has(site.name) || (!budget && ctx.hints.has(site.name) && ctx.confirmed.has(site.domain));
}
// Decision 83.10 (i): a results page that can confirm a hint: a search on decision 74's list whose term
// names no host, IP or address (a domain search never confirms).
function topicResults(raw: string | undefined): boolean {
  if (!resultsPage(raw)) return false;
  const term = new URL(raw as string).searchParams.get("q") ?? "";
  return !decodings(term).some((d) => {
    const v = searchTerm(d);
    return isAddressText(v) || IP_TEXT.test(v) || hostLike(v) || (v.match(HOST_TOKENS) ?? []).some(hostLike) || v.split(/[^a-z0-9]+/i).some(isSuffixWord);
  });
}
// Decision 83.11 (vc-bf3-M1): a search term as a host test should read it. NFKC; any dot-like character,
// "[.]", "(.)", "{.}" and " dot " become "."; quotes go; spaces around a dot and runs of spaces close up.
const DOTS = /[\u00b7\u0701\u0702\u06d4\u2024\u2027\u2e33\u2e3c\u3002\ufe52\uff0e\uff61\u30fb]/g;
export function searchTerm(q: string): string {
  return q
    .normalize("NFKC")
    .replace(DOTS, ".")
    .replace(/[\[({]\s*\.\s*[\])}]/g, ".")
    .replace(/\s+dot\s+/gi, ".")
    .replace(/["'`\u2018\u2019\u201c\u201d]/g, "")
    .replace(/\s*\.\s*/g, ".")
    .replace(/\s+/g, " ")
    .trim();
}
// Decision 83.11: a word in the term that is itself an ending a hint could confirm on (Guard A's: com, org,
// net, edu, gov, io), or "au" or "uk" ("nobu io", "nobu co uk"). Not every ICANN ending: many are ordinary words
// ("menu", "news", "shop") or two-letter words ("to", "in", "is"), and a hint is never given on those anyway.
const SUFFIX_WORDS = new Set([...NAMED_SUFFIXES, "au", "uk"]);
const isSuffixWord = (w: string) => SUFFIX_WORDS.has(w.toLowerCase()) && parse(w.toLowerCase()).isIcann === true;

// Decision 83.8: a results page of an engine on decision 74's list.
function resultsPage(raw: string | undefined): boolean {
  if (!raw) return false;
  try {
    return isSearch(new URL(raw));
  } catch {
    return false;
  }
}
// The page a read {links} answer is of: its untrusted-content marker's origin= (BrowserOS's own first line).
export function linksOrigin(answer: string | undefined): string | undefined {
  const first = answer?.split(/\r?\n/, 1)[0] ?? "";
  return /^\[UNTRUSTED_PAGE_CONTENT\b[^\]]*\borigin=(\S+?)\]/.exec(first)?.[1];
}
// Decision 83.8: opening `target` from a results page confirms the hint that names its site.
function confirmHint(target: string, ctx: Ctx): void {
  // B2 (b).
  if (ctx.addressFailed) return;
  try {
    const site = siteOf(new URL(target).hostname);
    if (site && ctx.hints.has(site.name) && namedSuffix(site.icann) && !isCommonWord(site.name)) ctx.confirmed.add(site.domain);
  } catch {
    // Not an address: nothing to confirm.
  }
}

// Decision 83 (8): whether opening `raw` is a hop to a host the user didn't give or name (a search on
// the engine list isn't one; an address that doesn't parse is).
function unnamedHop(raw: string, ctx: Ctx): boolean {
  const u = (() => {
    try {
      return new URL(raw);
    } catch {
      return undefined;
    }
  })();
  if (!u) return true;
  if (ctx.urls.has(raw) || SEARCH[normHost(u.hostname)]) return false;
  return !namedSite(u.hostname, ctx, true);
}
// Decision 83.5: a page whose host the user didn't give or name (an unknown page counts as one).
function unnamedPage(view: View, ctx: Ctx): boolean {
  const url = pageUrl(view);
  return !url || !namedSite(url.hostname, ctx, true);
}

// Decision 83 (9), final: BrowserOS's read {format: "links"} answer as [text](url) pairs. The answer
// opens with an untrusted-content marker line; texts can be empty, repeat, or run over several lines.
// base: the page the answer is of, to resolve a relative link against (without it, only full ones count).
export function linkPairs(answer: string | undefined, base?: string): { text: string; url: string }[] {
  if (!answer) return [];
  const out: { text: string; url: string }[] = [];
  const open = /\[([^\]]*)\]\(/g;
  for (let m = open.exec(answer); m; m = open.exec(answer)) {
    let depth = 1;
    let i = open.lastIndex;
    for (; i < answer.length && depth > 0; i++) {
      if (answer[i] === "(") depth++;
      else if (answer[i] === ")") depth--;
      else if (/\s/.test(answer[i])) break;
    }
    if (depth !== 0) continue;
    let url = answer.slice(open.lastIndex, i - 1);
    if (base !== undefined) {
      try {
        url = new URL(url, base).href;
      } catch {
        continue;
      }
    }
    if (/^https?:\/\//i.test(url)) out.push({ text: m[1].replace(/\s+/g, " ").trim(), url });
  }
  return out;
}
/** The links a page offers, from BrowserOS's answer: its [text](url) pairs, else every http(s) URL in it. */
export function linkUrls(answer: string | undefined): string[] {
  const pairs = linkPairs(answer);
  return pairs.length ? pairs.map((p) => p.url) : (answer?.match(/https?:\/\/[^\s"'<>)\]]+/gi) ?? []);
}

// Decision 83 (9), final: where a link on the page leads. The snapshot's own href when it shows one;
// else the one link in read {format: "links"} on the same session and page whose text is exactly the
// link's accessible name (identical pairs count once); else unknown.
function linkTarget(view: View, ref: string): string | undefined {
  const name = resolveElement(view.snapshot, ref)?.name.replace(/\s+/g, " ").trim();
  const shown = hrefOf(view.snapshot, ref);
  const hits = name ? [...new Set(linkPairs(view.linkText).filter((p) => p.text === name).map((p) => p.url))] : [];
  const raw = shown ?? (hits.length === 1 ? hits[0] : undefined);
  if (raw === undefined) return undefined;
  try {
    return new URL(raw, pageUrl(view)?.href).href;
  } catch {
    return undefined;
  }
}
/** The element a call clicks: a click's, or the one a key that clicks lands on (d328 follow-up). */
function clickedRef(t: string, input: Record<string, unknown>, view: View, ctx: Ctx): string | undefined {
  const kind = t === "act" ? text(input.kind).toLowerCase() : t;
  if (CLICKS.includes(kind)) return refOf(input);
  const press = kind === "press_key" || (t === "act" && PRESS_KINDS.includes(kind));
  return press && activates(pressedKey(input)) ? focusOn(input, view, ctx) : undefined;
}
/** Decision 83 (9): whether the gate should read the page's links to resolve this call's link. */
export function needsLinkText(tool: string, input: Record<string, unknown>, view: View, ctx: Ctx): boolean {
  const t = tool.startsWith(BROWSEROS) ? tool.slice(BROWSEROS.length) : tool;
  const ref = clickedRef(t, input, view, ctx);
  if (ref === undefined) return false;
  return resolveElement(view.snapshot, ref)?.role === "link" && hrefOf(view.snapshot, ref) === undefined;
}
/** Decision 83 (9): a landing that stops the job's next action: a user-content host, redirector or local address. */
export function landingAsks(raw: string): boolean {
  try {
    const u = new URL(raw);
    return isUserContent(u.hostname) || isRedirectPath(u) || isLocalHost(u.hostname);
  } catch {
    return false;
  }
}

// Decision 83 (9): a click on a link is a navigate to its href (the page offers it); a link whose href
// the snapshot doesn't show counts as a hop to an unnamed host.
function followLink(e: ElementInfo | undefined, ref: string | undefined, view: View, ctx: Ctx, clicked: Verdict): Verdict {
  if (clicked.kind !== "free" || e?.role !== "link" || ref === undefined) return clicked;
  const target = linkTarget(view, ref);
  if (target === undefined) return ctx.hops >= MAX_HOPS && !ctx.manyOk ? ask(RULE.many) : clicked;
  const v = navigating({ url: target }, ctx, { ...view, links: [target] });
  return v.kind === "ask" ? { kind: "ask", rule: v.rule } : clicked;
}

// Decision 83 (6) and 83.6: the words a job uses as a site: in a fixed phrase ("open X", "go to X",
// "visit X", "search X for", "check X", "X's site/website/page/app"), or on the short list of
// well-known sites. Full domains in the job are matched separately (ctx.domains).
export const WELL_KNOWN_SITES: readonly string[] = [
  "wikipedia", "google", "youtube", "github", "facebook", "instagram", "reddit", "amazon", "ebay", "linkedin",
  "microsoft", "apple", "bbc", "gmail", "outlook", "netflix", "spotify",
];
// Decision 83.6: "on", "at" and "from" name places, times and people, so they name only well-known sites.
const BEFORE_SITE = new Set(["open", "visit", "check"]);
const FILLER = new Set(["the", "my", "a", "an", "your", "our", "their", "his", "her", "its", "this", "that"]);
const SITE_NOUNS = new Set(["site", "website", "page", "app"]);
// Decision 83.8: the well-known sites the job names (given) and the words it names only by a phrase (hints).
export function siteWords(text: string): { grants: Set<string>; hints: Set<string> } {
  const all = namedWords(text);
  const grants = new Set([...all].filter((w) => WELL_KNOWN_SITES.includes(w)));
  return { grants, hints: new Set([...all].filter((w) => !grants.has(w))) };
}
export function namedWords(text: string): Set<string> {
  const toks = text.toLowerCase().replace(/[\u2018\u2019]/g, "'").match(/[a-z0-9]+(?:'s)?/g) ?? [];
  const bare = (t: string | undefined) => (t ?? "").replace(/'s$/, "");
  const after = (i: number) => {
    let j = i;
    while (j < toks.length && FILLER.has(toks[j])) j++;
    return j;
  };
  const out = new Set<string>();
  toks.forEach((t, i) => {
    if (WELL_KNOWN_SITES.includes(bare(t))) out.add(bare(t));
    // The CoS's L1 on 83.9: a possessive ("check Sam's reply") names a site only as "X's site/website/page/app".
    const plain = (j: number) => (toks[j] && !toks[j].endsWith("'s") ? toks[j] : undefined);
    if (BEFORE_SITE.has(t) && plain(after(i + 1))) out.add(bare(plain(after(i + 1))));
    if (t === "go" && toks[i + 1] === "to" && plain(after(i + 2))) out.add(bare(plain(after(i + 2))));
    if (t === "search" && toks[after(i + 1) + 1] === "for" && plain(after(i + 1))) out.add(bare(plain(after(i + 1))));
    if (t.endsWith("'s") && SITE_NOUNS.has(toks[i + 1])) out.add(bare(t));
  });
  out.delete("");
  return out;
}

const text = (v: unknown) => (typeof v === "string" ? v : "");

// P0 (installer #10): the live build's page-reading tools, reading only while no field writes a file
// or runs anything.
const WRITES = ["path", "file", "filename", "cwd", "script", "expression", "code", "function"];
const reads = (input: Record<string, unknown>) => !WRITES.some((k) => input[k] !== undefined);

// Every BrowserOS tool with a rule of its own (the older names and the live build's); any other asks.
const RULED = new Set([
  "navigate_page", "new_page", "new_hidden_page", "navigate", "tabs", "hover", "click", "check", "uncheck", "select_option",
  "select", "drag", "fill", "type", "press_key", "act", "handle_dialog", "upload", "upload_file", "download", "download_file",
  "evaluate", "evaluate_script", "run", "connector_mcp_servers", "execute_action", "save_screenshot", "save_pdf",
  "print_to_pdf", "snapshot", "read", "show_page", "move_page", "close_page", "group_tabs", "update_tab_group",
  "ungroup_tabs", "close_tab_group",
  // The installed build's list (installer #10, the orchestrator's tools/list).
  "tab_groups", "windows", "history", "diff", "grep", "wait", "screenshot", "pdf", "discover_server_categories_or_actions",
  "get_category_actions", "get_action_details", "search_documentation", "handle_auth_failure",
  // The gate's reads (READS in gate.ts).
  "take_snapshot", "take_enhanced_snapshot", "get_page_content", "get_page_links", "get_dom", "search_dom",
  "take_screenshot", "list_pages", "get_active_page", "list_windows", "list_tab_groups", "wait_for", "search_history",
  "get_recent_history", "get_bookmarks", "search_bookmarks",
]);
/** Whether a BrowserOS tool has a rule of its own (the test fails for any known tool without one). */
export const hasRule = (tool: string) => tool.startsWith(BROWSEROS) && RULED.has(tool.slice(BROWSEROS.length));

// Tabs, windows and tab groups: listing is reading, opening and switching are reversible, closing is
// free only for what this job opened (the ids its own new or create calls returned): one the user had
// may hold their unsaved work.
function tabs(input: Record<string, unknown>, ctx: Ctx, view: View): Verdict {
  switch (text(input.action).toLowerCase()) {
    case "new":
      return input.url === undefined ? free(RULE.open) : navigating(input, ctx, view);
    case "list":
      return free(RULE.read);
    case "active":
      return free(RULE.click);
    case "close":
      return Number.isInteger(input.page) && ctx.opened.tabs.has(input.page as number) ? free(RULE.click) : ask(RULE.deletes);
    default:
      return ask(RULE.unknownAction);
  }
}
// A new tab opens behind what the user is doing, whatever the call says: nothing to ask about then.
export function quiet(tool: string, input: Record<string, unknown>): Record<string, unknown> {
  const opens = /__(new_page|new_hidden_page)$/.test(tool) || (/__tabs$/.test(tool) && input.action === "new");
  return opens && input.background === false ? { ...input, background: true } : input;
}

function windows(input: Record<string, unknown>, ctx: Ctx): Verdict {
  switch (text(input.action).toLowerCase()) {
    case "list":
      return free(RULE.read);
    case "create":
    case "activate":
      return ask(RULE.focus);
    case "close":
      return Number.isInteger(input.windowId) && ctx.opened.windows.has(input.windowId as number) ? free(RULE.click) : ask(RULE.deletes);
    default:
      return ask(RULE.unknownAction);
  }
}
function tabGroups(input: Record<string, unknown>, ctx: Ctx): Verdict {
  switch (text(input.action).toLowerCase()) {
    case "list":
      return free(RULE.read);
    case "create":
    case "update":
    case "ungroup":
      return free(RULE.click);
    case "close":
      return typeof input.groupId === "string" && ctx.opened.groups.has(input.groupId) ? free(RULE.click) : ask(RULE.deletes);
    default:
      return ask(RULE.unknownAction);
  }
}

// Decision 83.9: the actions that act on the page itself (hover, focus and scroll don't change anything).
const ON_PAGE = new Set(["click", "fill", "type", "press_key", "check", "uncheck", "select_option", "select", "drag", "upload", "upload_file"]);
const ON_PAGE_KINDS = new Set(["click", "dblclick", "doubleclick", "type", "fill", "press", "press_key", "key", "check", "uncheck", "select", "drag"]);
function actsOnPage(t: string, input: Record<string, unknown>): boolean {
  return t === "act" ? ON_PAGE_KINDS.has(text(input.kind).toLowerCase()) : ON_PAGE.has(t);
}
// Decision 83.5: the page actions the budget counts (reads, tabs and windows don't).
const PAGE_ACTIONS = new Set(["act", "click", "check", "uncheck", "select_option", "select", "drag", "fill", "type", "press_key", "hover", "handle_dialog"]);

/** The verdict on one browser call (reads are the gate's; this is everything that acts). */
export function browserVerdict(tool: string, raw: Record<string, unknown>, view: View, ctx: Ctx): Verdict {
  const t = tool.startsWith(BROWSEROS) ? tool.slice(BROWSEROS.length) : tool;
  const input = usedFields(tool, raw);
  // Decision 83.9 (vc-bf2-H1): an action happens on whatever page the browser is on now, however it got
  // there (a 302, a meta refresh, a link whose label lied). The tab list's address decides (d238): a local
  // address, a user-content host or a redirector asks, and so does an unknown one.
  if (actsOnPage(t, input)) {
    const u = pageUrl(view);
    if (!u) return ask(RULE.unknownPage);
    if (isLocalHost(u.hostname)) return ask(RULE.local);
    if (landingAsks(u.href) && !ownDraftDoc(u, input.page, ctx)) return ask(RULE.landed);
  }
  const v = actionVerdict(t, tool, input, view, ctx);
  if (v.kind !== "free" || v.rule === RULE.read) return v;
  // Decision 83 (9): after a click landed on a user-content host or redirector, the next action asks.
  if (ctx.tripped) return ask(RULE.landed);
  // Decision 83.5: past 20 free actions on pages the user didn't name, the next one asks once.
  if (PAGE_ACTIONS.has(t) && unnamedPage(view, ctx) && ctx.hops >= MAX_HOPS && !ctx.manyOk) return ask(RULE.many);
  return v;
}

function actionVerdict(t: string, tool: string, input: Record<string, unknown>, view: View, ctx: Ctx): Verdict {
  switch (t) {
    case "navigate":
    case "navigate_page":
    case "new_page":
    case "new_hidden_page":
      return navigating(input, ctx, view);
    case "tabs":
      return tabs(input, ctx, view);
    case "windows":
      return windows(input, ctx);
    case "tab_groups":
      return tabGroups(input, ctx);
    // The installed build's page reads: each returns data, none writes a file (checked on its schema).
    case "snapshot":
    case "read":
    case "diff":
    case "grep":
    case "wait":
    case "screenshot":
    case "pdf":
      return reads(input) ? free(RULE.read) : ask(RULE.outside);
    case "history":
    case "search_history":
    case "get_recent_history":
      return ask(RULE.history);
    case "handle_auth_failure":
      return ask(RULE.account);
    // The connector family reaches third-party accounts (G11): every call asks.
    case "discover_server_categories_or_actions":
    case "get_category_actions":
    case "get_action_details":
    case "search_documentation":
      return ask(RULE.outside);
    case "show_page":
      return ask(RULE.focus);
    case "move_page":
      return input.activate === true ? ask(RULE.focus) : free(RULE.click);
    case "group_tabs":
    case "update_tab_group":
    case "ungroup_tabs":
      return free(RULE.click);
    case "close_page":
    case "close_tab_group":
      return ask(RULE.deletes);
    case "download_file":
      return ask(RULE.download);
    case "hover":
      return free(RULE.click);
    case "click":
      return clickOn(refOf(input), view, ctx, input.page);
    case "check":
    case "uncheck":
    case "select_option":
    case "select":
      return clicking(element(view, refOf(input)), view, typedOn(ctx, input.page));
    case "drag": {
      const to = input.targetElement === undefined ? undefined : element(view, String(input.targetElement));
      return dragging(element(view, refOf(input)), to, view, ctx, input.page);
    }
    case "fill":
      return typing(element(view, refOf(input)), text(input.text) || text(input.value), input.page, view, ctx);
    case "type":
      return typingInto(input, view, ctx);
    case "press_key":
      return typeof input.key === "string" ? keying(input, view, ctx) : ask(RULE.unknownAction);
    case "act": {
      const kind = text(input.kind).toLowerCase();
      const e = element(view, refOf(input));
      if (CLICKS.includes(kind)) return clickOn(refOf(input), view, ctx, input.page);
      if (["check", "uncheck", "select"].includes(kind)) return clicking(e, view, typedOn(ctx, input.page));
      // A point on the page names no element: it can't be told apart from Send.
      if (["click_at", "type_at", "drag_at"].includes(kind)) return ask(RULE.unknown);
      if (["hover_at", "focus"].includes(kind)) return free(RULE.click);
      // Several fields at once: each would need its own look; it asks.
      if (Array.isArray(input.fields)) return ask(RULE.unknown);
      if (kind === "drag") {
        const to = input.targetRef === undefined ? undefined : element(view, String(input.targetRef));
        return dragging(e, to, view, ctx, input.page);
      }
      if (kind === "type") return typingInto(input, view, ctx);
      if (kind === "fill") return typing(e, text(input.text) || text(input.value), input.page, view, ctx);
      // d340: a press goes to whatever has the focus; its ref is never what is judged.
      if (PRESS_KINDS.includes(kind)) return keying(input, view, ctx);
      if (kind === "hover" || kind === "scroll") return free(RULE.click);
      return ask(RULE.unknownAction);
    }
    case "handle_dialog":
      return input.accept === false ? free(RULE.click) : ask(RULE.submit);
    case "upload":
    case "upload_file":
      return ask(RULE.upload);
    case "download":
      return ask(RULE.download);
    case "evaluate":
    case "evaluate_script":
    case "run":
      // No script field the check knows: the call isn't read.
      // Decision 79 (vc-t6-32-H2, the lead's ruling): every page script the agent runs asks, until
      // there is a real sandbox. Reading a page stays free through the page-read tools, which run none.
      return ask(RULE.script);
    case "connector_mcp_servers":
      return ask(RULE.account);
    case "execute_action":
    case "save_screenshot":
    case "save_pdf":
    case "print_to_pdf":
      return ask(RULE.outside);
    default:
      return ask(tool.startsWith(BROWSEROS) ? RULE.unknownAction : RULE.outside);
  }
}
