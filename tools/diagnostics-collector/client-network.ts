/**
 * The sender limits on the open routes, `POST /submit` and `POST /checkin`:
 * how many requests one network may make a minute.
 *
 * The daily admission quotas are shared by every sender, so without this one
 * sender could spend a day's quota alone. The count is Cloudflare's: the
 * network goes to a rate-limiting binding, which forgets it within a minute.
 * It is never stored, logged or put in a report.
 */
import type { RateLimiter } from "./env.ts";

/**
 * The part of the day's report quota that a network's reports past its steady
 * rate may use. Reports come in short runs (a burst, then the job that
 * failed), which this lets through; once it is used up a network gets its
 * steady rate only.
 */
export const BURST_SHARE = 0.25;

/** A dotted IPv4 address: four numbers up to 255, without leading zeros. */
const IPV4 = /^(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)(?:\.(?!$)|$)){4}$/;

/** How many 16-bit groups of an IPv6 address name a network: a /48, the size one site is given. */
const NETWORK_GROUPS = 3;

/**
 * The network an address belongs to.
 *
 * @param address - The client's address, as Cloudflare sends it in
 *   `CF-Connecting-IP`, or null when the header is missing.
 * @returns An IPv4 address as it is, an IPv6 address's /48 (its first three
 *   groups, in lowercase without leading zeros), or `unknown` for anything
 *   else, which all share one limit.
 */
export function clientNetwork(address: string | null): string {
  if (address === null) return "unknown";
  if (IPV4.test(address)) return address;
  if (!/^[0-9a-f:.]{2,45}$/i.test(address) || !address.includes(":")) return "unknown";
  let host: string;
  try {
    // The URL parser checks the address and writes it one way.
    host = new URL(`http://[${address}]/`).hostname.slice(1, -1);
  } catch {
    return "unknown";
  }
  const [head = "", tail] = host.split("::");
  const groups = head === "" ? [] : head.split(":");
  if (tail !== undefined) {
    const end = tail === "" ? [] : tail.split(":");
    groups.push(...Array<string>(8 - groups.length - end.length).fill("0"), ...end);
  }
  // An IPv4 address written as IPv6 (::ffff:a.b.c.d) is that IPv4 address.
  if (groups.slice(0, 6).join(":") === "0:0:0:0:0:ffff") {
    const bits = groups.slice(6).map((group) => Number.parseInt(group, 16));
    return bits.flatMap((n) => [n >> 8, n & 255]).join(".");
  }
  return `${groups.slice(0, NETWORK_GROUPS).join(":")}::/48`;
}

/**
 * Counts one request against its sender's network.
 *
 * @param limiter - The route's binding; without one nothing is limited.
 * @param request - The request.
 * @returns Whether the request is within the limit. A binding that fails
 *   lets it through: the daily quotas still hold.
 */
export async function withinSenderLimit(
  limiter: RateLimiter | undefined,
  request: Request,
): Promise<boolean> {
  if (!limiter) return true;
  try {
    return (await limiter.limit({ key: clientNetwork(request.headers.get("CF-Connecting-IP")) }))
      .success;
  } catch (err) {
    console.error(`sender limit failed: ${err instanceof Error ? err.name : "unknown error"}`);
    return true;
  }
}
