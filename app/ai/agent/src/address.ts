// B+1: check_address. Says whether an address the user named exists, whether it answers, and which close endings
// exist. Never an address taken from a page or an answer: a lookup alone can carry data out.
import { lookup } from "node:dns/promises";
import { request as httpRequest } from "node:http";
import { request as httpsRequest } from "node:https";
import { BlockList, isIP, type LookupFunction } from "node:net";
import { hostsIn } from "./gate.ts";
import { isLocalHost, normHost, siteOf } from "./policy.ts";

export type Net = {
  // Every address a name leads to; none when there is no such name. Rejects when that can't be told.
  resolve(host: string): Promise<string[]>;
  // HEAD on the URL's root, connected to `address`: the status code. No cookies, no redirect followed.
  head(url: URL, address: string, signal: AbortSignal): Promise<number>;
};

export const ENDINGS = [
  "com", "org", "net", "edu", "gov", "io", "co", "app", "dev", "info", "us", "ca", "de",
  "co.uk", "org.uk", "ac.uk", "com.au", "org.au", "edu.au", "co.nz", "ac.nz", "co.in", "ac.in",
];
export const MAX_CHECKS = 3;
export const MAX_LOOKUPS = 30;
const NOT_NAMED = "Only an address the user gave (in this job, a shortcut, or their own earlier messages), or that name with another ending, can be checked.";
const NO_MORE = `No more address checks in this job (${MAX_CHECKS}).`;

// The user's own machine and networks, and the ranges no public site is on.
const local = new BlockList();
for (const [net, bits] of [["0.0.0.0", 8], ["10.0.0.0", 8], ["100.64.0.0", 10], ["127.0.0.0", 8], ["169.254.0.0", 16], ["172.16.0.0", 12], ["192.168.0.0", 16], ["224.0.0.0", 3]] as const)
  local.addSubnet(net, bits, "ipv4");
for (const [net, bits] of [["::", 127], ["fc00::", 7], ["fe80::", 10], ["ff00::", 8]] as const) local.addSubnet(net, bits, "ipv6");
const isLocalAddress = (ip: string) => local.check(ip, isIP(ip) === 6 ? "ipv6" : "ipv4");

export const realNet: Net = {
  async resolve(host) {
    try {
      return (await lookup(host, { all: true })).map((a) => a.address);
    } catch (e) {
      const code = (e as NodeJS.ErrnoException).code;
      if (code === "ENOTFOUND" || code === "ENODATA") return [];
      throw e;
    }
  },
  head(url, address, signal) {
    const family = isIP(address);
    // The address that was checked, never a second lookup.
    const pinned: LookupFunction = (_host, options, done) => (options.all ? done(null, [{ address, family }]) : done(null, address, family));
    return new Promise((resolve, reject) => {
      const send = url.protocol === "http:" ? httpRequest : httpsRequest;
      const req = send(url, { method: "HEAD", agent: false, signal, lookup: pinned }, (res) => {
        resolve(res.statusCode ?? 0);
        req.destroy();
      });
      req.on("error", reject);
      req.end();
    });
  },
};

const hostOf = (address: string) => {
  try {
    return normHost(new URL(address.includes("://") ? address : `https://${address}`).hostname);
  } catch {
    return "";
  }
};
const problemOf = (e: unknown) => {
  const { name, code = "" } = e as NodeJS.ErrnoException;
  if (name === "AbortError" || name === "TimeoutError") return "no answer within 5 seconds";
  return /CERT|SELF_SIGNED|UNABLE_TO_|ERR_TLS/.test(code) ? "its certificate is not valid" : "the connection failed";
};

/** One job's checks. `userTexts`: the job, its shortcuts and, in a reply, what the user typed before. */
export function addressCheck(userTexts: string[], net: Net = realNet, limitMs = 5000) {
  const said = userTexts.join("\n");
  const named = new Set([...hostsIn(said), ...(said.match(/https?:\/\/[^\s"'<>),]+/gi) ?? []).map(hostOf)].map(normHost).filter(Boolean));
  const plainHttp = new Set((said.match(/\bhttp:\/\/[^\s"'<>),]+/gi) ?? []).map(hostOf));
  const otherEndings = (host: string) => {
    const name = siteOf(host)?.name;
    return name ? ENDINGS.map((e) => `${name}.${e}`) : [];
  };
  const variants = new Set([...named].flatMap(otherEndings));
  let checks = 0;
  let lookups = 0;

  // What a name answered stays for the job, so asking again costs no lookup. Not a failure: that may pass.
  const answered = new Map<string, { ip: string } | "none" | "local">();
  // "none": no such name. "unknown": it can't be told. "local": never to be asked anything.
  const find = async (host: string, counted = true): Promise<{ ip: string } | "none" | "unknown" | "local"> => {
    const before = answered.get(host);
    if (before !== undefined) return before;
    if (counted) lookups++;
    let timer: NodeJS.Timeout | undefined;
    try {
      const late = new Promise<never>((_, reject) => (timer = setTimeout(() => reject(new Error("late")), limitMs)));
      const ips = await Promise.race([net.resolve(host), late]);
      const found = ips.length === 0 ? "none" : ips.some(isLocalAddress) ? "local" : { ip: ips[0] };
      answered.set(host, found);
      return found;
    } catch {
      return "unknown";
    } finally {
      clearTimeout(timer);
    }
  };

  const list = async (host: string) => {
    const others = otherEndings(host).filter((h) => h !== host);
    let left = MAX_LOOKUPS - lookups;
    // One already answered costs nothing, so it is always in.
    const asked = others.filter((h) => answered.has(h) || left-- > 0);
    const results = await Promise.all(asked.map((h) => find(h)));
    return { exist: asked.filter((_, i) => typeof results[i] === "object"), all: asked.length === others.length };
  };

  // AI-11: BrowserOS shows a dead address as a page that worked. Only an address check_address would take is
  // looked up, and only a dead one counts as a check. undefined: nothing to say. null: it does not exist and no
  // check is left for its other endings. Else the endings of its name that do exist.
  const gone = async (address: string): Promise<string[] | null | undefined> => {
    if (!/^https?:\/\//i.test(address)) return undefined;
    const host = hostOf(address);
    if ((!named.has(host) && !variants.has(host)) || isLocalHost(host)) return undefined;
    // The browser has just asked for this name, so this lookup is not one of the check's.
    if ((await find(host, false)) !== "none") return undefined;
    if (checks >= MAX_CHECKS || lookups >= MAX_LOOKUPS) return null;
    checks++;
    return (await list(host)).exist;
  };

  const check = async (address: string, endings = false): Promise<{ ok: boolean; text: string }> => {
    const host = hostOf(address);
    const exact = named.has(host);
    if (!exact && !variants.has(host)) return { ok: false, text: NOT_NAMED };
    if (checks >= MAX_CHECKS || lookups >= MAX_LOOKUPS) return { ok: false, text: NO_MORE };
    checks++;
    const out: Record<string, unknown> = { address: host };
    const found = isLocalHost(host) ? "local" : await find(host);
    if (found === "local") return { ok: true, text: JSON.stringify({ ...out, problem: "a local address" }) };
    if (found === "unknown") Object.assign(out, { exists: "unknown", problem: "the lookup failed, so it isn't known" });
    else if (found === "none") out.exists = false;
    else if (!exact) Object.assign(out, { exists: true, answers: "not checked" });
    else {
      const url = new URL(`${plainHttp.has(host) ? "http" : "https"}://${host}/`);
      try {
        const status = await net.head(url, found.ip, AbortSignal.timeout(limitMs));
        Object.assign(out, { exists: true, answers: true, status });
      } catch (e) {
        Object.assign(out, { exists: true, answers: false, problem: problemOf(e) });
      }
    }
    if (endings || out.exists === false || out.answers === false) {
      const { exist, all } = await list(host);
      out.other_endings = exist;
      if (!all) out.endings_not_all_checked = true;
    }
    return { ok: true, text: JSON.stringify(out) };
  };
  return Object.assign(check, { gone });
}
