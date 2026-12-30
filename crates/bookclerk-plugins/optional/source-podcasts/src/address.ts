/**
 * Addresses: which may be read, and which belong to one person.
 */

/** Longest address the host takes (the ABI's `maxShowAddressBytes`). */
const MAX_ADDRESS_BYTES = 2048;

/** Sites that give each paying member a feed of their own, by host suffix. */
const MEMBER_HOSTS: readonly string[] = [
  "patreon.com",
  "memberful.com",
  "supportingcast.fm",
  "supercast.com",
  "supercast.tech",
  "supercast.fm",
  "glow.fm",
  "slate.com",
];

/** Query names that carry a key or a person's name. */
const SECRET_NAMES =
  /^(?:.*[-_])?(?:auth|authorization|token|key|apikey|secret|password|passwd|pass|pwd|sig|signature|hash|session|sid|uid|user|userid|username|member|memberid|email|access|private|code|credential)s?$/i;

/** Path parts that say a feed is not for everyone. */
const PRIVATE_PATH = /\/(?:private|members?|premium|subscribers?|patrons?|vip)(?:\/|$)/i;

/** A path part that is one long random word, as a key in a path is. */
const RANDOM_PART = /^(?=.*[0-9])(?=.*[A-Za-z])[A-Za-z0-9_-]{28,}$/;

/** A UUID, which feeds of everyone have in their path too. */
const UUID = /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i;

/**
 * Reads a web address.
 *
 * @param raw - The address, or what a feed says is one.
 * @param base - What a relative address is relative to.
 * @returns The address; `undefined` when it is not `https` or `http` or is
 *   too long.
 */
export function webAddress(raw: string | undefined, base?: string): URL | undefined {
  const text = raw?.trim() ?? "";
  if (text === "" || text.length > MAX_ADDRESS_BYTES) return undefined;
  let url: URL;
  try {
    url = new URL(text, base);
  } catch {
    return undefined;
  }
  if (url.protocol !== "https:" && url.protocol !== "http:") return undefined;
  if (url.hostname === "" || url.href.length > MAX_ADDRESS_BYTES) return undefined;
  return url;
}

/**
 * Whether an address looks like one person's own: it holds a name, a
 * password or a key, or is on a site that gives each member a feed.
 *
 * It errs on the side of yes: a feed taken for a member's stays private,
 * while a member's key taken for a public address could be shown to others.
 *
 * @param url - The address.
 * @returns Whether it does.
 */
export function looksPersonal(url: URL): boolean {
  if (url.username !== "" || url.password !== "") return true;
  const host = url.hostname.toLowerCase();
  if (MEMBER_HOSTS.some((site) => host === site || host.endsWith(`.${site}`))) return true;
  for (const [name, value] of url.searchParams) {
    if (value !== "" && SECRET_NAMES.test(name)) return true;
    if (RANDOM_PART.test(value) && !UUID.test(value)) return true;
  }
  if (PRIVATE_PATH.test(url.pathname)) return true;
  return url.pathname.split("/").some((part) => RANDOM_PART.test(part) && !UUID.test(part));
}

/**
 * A link as the host may show it to everyone.
 *
 * The host takes only a host's name (no address of numbers) and no user.
 *
 * @param raw - The link.
 * @param base - What a relative one is relative to.
 * @returns The link; `undefined` for one that is no web page or may hold a
 *   key.
 */
export function publicLink(raw: string | undefined, base?: string): string | undefined {
  const url = webAddress(raw, base);
  if (url === undefined || looksPersonal(url)) return undefined;
  return namesHost(url) ? url.href : undefined;
}

/**
 * Whether an address names its host by a well-formed name rather than by
 * numbers, as the host requires of every address it is given back.
 *
 * @param url - The address.
 * @returns Whether it does.
 */
export function namesHost(url: URL): boolean {
  const labels = url.hostname.split(".");
  return (
    labels.every((label) => /^[a-z0-9-]{1,63}$/i.test(label)) &&
    !/^(?:[0-9]+|0x[0-9a-f]*)$/i.test(labels.at(-1) ?? "")
  );
}
