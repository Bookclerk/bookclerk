/**
 * `fetch` for the daemon's routes that tells the live client about reads
 * that failed, so a panel whose first read failed is read again (see
 * `LiveClient.readFailed`).
 */

import { noteReadFailed } from "@/lib/live";

/**
 * Sends a request like the global `fetch`, and reports a GET that got no
 * answer or a server error. A request the page gave up is not reported: its
 * caller knows whether that was a failure.
 *
 * @param input - The address.
 * @param init - The request's options.
 * @returns The answer, whatever its status.
 */
export async function liveFetch(input: RequestInfo | URL, init?: RequestInit): Promise<Response> {
  const read = (init?.method ?? "GET").toUpperCase() === "GET";
  try {
    const res = await fetch(input, init);
    if (read && res.status >= 500) noteReadFailed();
    return res;
  } catch (err) {
    const gaveUp = err instanceof DOMException && err.name === "AbortError";
    if (read && !gaveUp) noteReadFailed();
    throw err;
  }
}
