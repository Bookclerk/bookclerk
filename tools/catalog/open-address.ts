// Which web addresses the podcast checks may ask, and how they name
// themselves (docs/adr/global-catalog.md#feed-checks).
//
// Feeds and hubs are named by the public, so only a named host on the open
// internet is asked.

/** How the checks name themselves to the sites they read. */
export const USER_AGENT = "Bookclerk-catalog/1.0 (+https://github.com/Bookclerk/bookclerk)";

/** Endings of names that lead into a private network, or nowhere. */
const LOCAL_NAME =
  /\.(?:local|localhost|internal|intranet|lan|home|corp|private|test|invalid|example|onion|arpa)$/;

/**
 * Whether an address names a host on the open internet: http or https, no
 * user or password, and a dotted name that is neither an IP address nor of
 * a kind only a private network has.
 *
 * @param url - The address.
 * @returns True when it may be asked.
 */
export function isOpenAddress(url: URL): boolean {
  if (url.protocol !== "https:" && url.protocol !== "http:") return false;
  if (url.username !== "" || url.password !== "") return false;
  const host = url.hostname.replace(/\.$/, "");
  // URL.parse writes every spelling of an IPv4 address as four numbers.
  if (host.startsWith("[") || /^[\d.]+$/.test(host)) return false;
  return host.includes(".") && !LOCAL_NAME.test(`.${host}`);
}
