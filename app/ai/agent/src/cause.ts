// B+5: what can be said about why a step failed. The sentence is one of these and no other: it is picked by our
// own reading of BrowserOS's error words, and holds no page text, address or error text.
export const CAUSES = {
  not_found: "Cause: the address does not exist (its name can't be found).",
  refused: "Cause: the site did not accept the connection.",
  offline: "Cause: this computer has no network connection.",
  certificate: "Cause: the site's certificate is not valid.",
  timeout: "Cause: the page did not answer in time.",
  unreachable: "Cause: the browser could not reach the site. Check the address with check_address, or search for the site by name.",
  gone: "Cause: the element is no longer on the page. Take a new snapshot.",
  waited: "Cause: what you waited for did not appear in time. Look at the page to see what is there.",
  minimised:
    "Cause: the window is minimised, so no picture can be taken. Use snapshot, read or grep instead, and leave the window where it is: bringing it forward would take the user's focus.",
  no_page: "Cause: that tab is no longer open.",
  browser_closed: "Cause: BrowserOS is closed or not answering. Call open_browser by itself.",
  sign_in: "Cause: the page asks for a sign-in, which only the user can do. Take no action on it; tell the user to sign in there.",
  unknown: "Cause: not known. Check it before you act on it.",
} as const;
export type Cause = keyof typeof CAUSES;

// The endings are the user's own name with endings from check_address's list: no page's words.
export const deadAddress = (endings: string[] | null) =>
  `${CAUSES.not_found}${endings === null ? "" : endings.length ? ` Endings of this name that do exist: ${endings.join(", ")}.` : " No other ending of this name was found."}`;

// BrowserOS's own error words, checked against a real run; the net:: codes are Chromium's. The first match wins.
const WORDS: [Cause, RegExp][] = [
  ["not_found", /ERR_NAME_NOT_RESOLVED/],
  ["offline", /ERR_INTERNET_DISCONNECTED/],
  ["certificate", /ERR_CERT_|ERR_SSL_/],
  ["timeout", /ERR_(CONNECTION_)?TIMED_OUT/],
  ["refused", /ERR_CONNECTION_(REFUSED|RESET|CLOSED)/],
  ["browser_closed", /ECONNREFUSED|ECONNRESET|fetch failed|connection closed|not connected/i],
  ["minimised", /\b0 (width|height)\b/i],
  ["no_page", /unknown page|no page with|page \d+ (was )?(not found|does not exist)|no active page|target (page )?(was )?closed/i],
  ["gone", /(element|ref|node)\b[^\n]{0,40}\b(not found|no longer|detached)|stale (ref|element)|unknown ref/i],
  ["timeout", /\btimed out\b|\btimeout\b/i],
  ["certificate", /Your connection is not private/],
  ["unreachable", /This site can\u2019t be reached/],
];

// The browser's own error page comes back as a load that worked. It is told by its heading's shape in the
// snapshot (also inside a result already turned to JSON), and only the heading is handed on: no page's words.
export const errorHeading = (said: string) =>
  /heading \\?"(This site can\u2019t be reached|Your connection is not private)\\?" \[level=1\]/.exec(said)?.[0];
// A wait that ran out is a success too.
export const waitedOut = (said: string) => /timed out after \d+ ?ms waiting for /.test(said);
export const causeOf = (error: string): Cause => WORDS.find(([, re]) => re.test(error))?.[0] ?? "unknown";
