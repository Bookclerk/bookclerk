/**
 * The addresses the server answers at (`daemon.listen`), between the text the
 * server stores and what the settings page edits.
 *
 * @module
 */

/** The port a new address starts with. */
export const DEFAULT_PORT = "8787";

/** One address the server listens on. */
export interface ListenAddress {
  /** An IP address, without the brackets of an IPv6 one. */
  host: string;
  /** Its port, as typed. */
  port: string;
}

/**
 * Who can open the server: programs on this computer, every device on the
 * network, or whoever reaches the exact addresses the operator typed.
 */
export type ListenReach = "computer" | "network" | "custom";

/** The addresses of each reach that is not typed by hand: IPv4, then IPv6. */
const REACH_HOSTS: Record<Exclude<ListenReach, "custom">, readonly [string, string]> = {
  computer: ["127.0.0.1", "::1"],
  network: ["0.0.0.0", "::"],
};

/**
 * Splits one stored address (`127.0.0.1:8787`, `[::1]:8787`).
 *
 * @param text - The address.
 * @returns Its host and port; {@link DEFAULT_PORT} when it names no port.
 */
export function splitListenAddress(text: string): ListenAddress {
  const trimmed = text.trim();
  const bracketed = /^\[([^\]]+)\]:(\d+)$/.exec(trimmed);
  if (bracketed) return { host: bracketed[1], port: bracketed[2] };
  const plain = /^([^:]+):(\d+)$/.exec(trimmed);
  if (plain) return { host: plain[1], port: plain[2] };
  return { host: trimmed, port: DEFAULT_PORT };
}

/**
 * Joins a host and port the way the server reads them.
 *
 * @param address - The address; `localhost` counts as `127.0.0.1`.
 * @returns Such as `127.0.0.1:8787`, with an IPv6 host in brackets.
 */
export function joinListenAddress(address: ListenAddress): string {
  const typed = address.host.trim().replace(/^\[|\]$/g, "");
  const host = /^localhost\.?$/i.test(typed) ? "127.0.0.1" : typed;
  const port = address.port.trim() || DEFAULT_PORT;
  return host.includes(":") ? `[${host}]:${port}` : `${host}:${port}`;
}

/**
 * Reads the stored list.
 *
 * @param stored - Addresses joined by commas.
 * @returns The addresses; this computer's two when the list is empty.
 */
export function parseListenAddresses(stored: string): ListenAddress[] {
  const parts = stored
    .split(",")
    .map((part) => part.trim())
    .filter(Boolean);
  return parts.length > 0
    ? parts.map(splitListenAddress)
    : REACH_HOSTS.computer.map((host) => ({ host, port: DEFAULT_PORT }));
}

/**
 * Writes the list the server stores.
 *
 * @param addresses - The addresses; one with no host is left out.
 * @returns The addresses joined by commas.
 */
export function formatListenAddresses(addresses: readonly ListenAddress[]): string {
  return addresses
    .filter((address) => address.host.trim())
    .map(joinListenAddress)
    .join(",");
}

/**
 * Who the addresses let in.
 *
 * @param addresses - The addresses.
 * @returns `computer` or `network` for exactly those two addresses on one
 *   port, else `custom`.
 */
export function listenReach(addresses: readonly ListenAddress[]): ListenReach {
  if (addresses.length === 2 && addresses[0].port.trim() === addresses[1].port.trim()) {
    const hosts = new Set(addresses.map((address) => address.host.trim()));
    for (const reach of ["computer", "network"] as const) {
      if (REACH_HOSTS[reach].every((host) => hosts.has(host))) return reach;
    }
  }
  return "custom";
}

/**
 * The addresses of a reach.
 *
 * @param reach - This computer only, or every device on the network.
 * @param port - The port for both.
 * @returns The IPv4 and the IPv6 address.
 */
export function addressesForReach(
  reach: Exclude<ListenReach, "custom">,
  port: string,
): ListenAddress[] {
  return REACH_HOSTS[reach].map((host) => ({ host, port }));
}

/**
 * What is wrong with a port.
 *
 * @param port - The port as typed.
 * @returns The problem, or `null` when it is a port.
 */
export function portProblem(port: string): string | null {
  const trimmed = port.trim();
  if (!trimmed) return "Enter a port.";
  const value = /^\d+$/.test(trimmed) ? Number(trimmed) : 0;
  return value >= 1 && value <= 65535 ? null : "A port is a number from 1 to 65535.";
}

/**
 * What is wrong with a list of addresses.
 *
 * @param addresses - The addresses as typed.
 * @returns The first problem, or `null` when the list can be saved.
 */
export function listenProblem(addresses: readonly ListenAddress[]): string | null {
  const typed = addresses.filter((address) => address.host.trim());
  if (typed.length === 0) return "Add at least one address.";
  for (const address of typed) {
    const problem = portProblem(address.port);
    if (problem) return problem;
  }
  return null;
}
