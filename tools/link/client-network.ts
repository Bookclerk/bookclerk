// The network a client address belongs to, which is what the per-visitor
// limits count.
//
// A provider gives one customer at least an IPv6 /64, whose devices can use
// any of its 2^64 addresses, so counting single addresses would let one
// visitor start over at will. bookclerkd counts sign-in attempts the same
// way (`client_network` in crates/bookclerkd-auth/src/auth.rs), and so does
// the hosted demo (tools/demo/src/client-network.ts).

/** How many 16-bit groups of an IPv6 address name a /64 network. */
const NETWORK_GROUPS = 4;

/**
 * The network an address belongs to.
 *
 * @param address - The client's address, as Cloudflare sends it in
 *   `CF-Connecting-IP`, or null when the header is missing.
 * @returns An IPv4 address as it is, an IPv6 address's /64 (its first four
 *   groups, in lowercase without leading zeros), or `unknown` for a missing
 *   or malformed address, which all share one count.
 */
export function clientNetwork(address: string | null): string {
  if (!address) return "unknown";
  if (!address.includes(":")) return address;
  if (!/^[0-9a-f:.]{2,45}$/i.test(address)) return "unknown";
  let host: string;
  try {
    // The URL parser checks the address and writes it one way.
    host = new URL(`http://[${address}]/`).hostname.slice(1, -1);
  } catch {
    return "unknown";
  }
  const [head = "", tail = ""] = host.split("::");
  const groups = head === "" ? [] : head.split(":");
  const end = tail === "" ? [] : tail.split(":");
  groups.push(...Array<string>(8 - groups.length - end.length).fill("0"), ...end);
  // An IPv4 address written as IPv6 (::ffff:a.b.c.d) is that IPv4 address.
  if (groups.slice(0, 6).join(":") === "0:0:0:0:0:ffff") {
    const bits = groups.slice(6).map((group) => Number.parseInt(group, 16));
    return bits.flatMap((n) => [n >> 8, n & 255]).join(".");
  }
  return `${groups.slice(0, NETWORK_GROUPS).join(":")}::/64`;
}
