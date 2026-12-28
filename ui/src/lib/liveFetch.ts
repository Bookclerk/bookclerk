/**
 * `fetch` for the daemon's routes that tells the live client about reads
 * that failed, so a panel whose first read failed is read again (see
 * `LiveClient.readFailed`).
 */

import { noteReadFailed } from "@/lib/live";

/**
 * Reports a failed read, unless the page gave the request up.
 *
 * @param err - What the request or its body failed with.
 */
function noteUnlessGivenUp(err: unknown) {
  if (!(err instanceof DOMException && err.name === "AbortError")) noteReadFailed();
}

/**
 * Makes an answer report a body that breaks off or cannot be parsed.
 *
 * @param res - The answer whose `json` and `text` to watch.
 */
function watchBody(res: Response) {
  const json = res.json.bind(res);
  const text = res.text.bind(res);
  const watched = async <T>(body: Promise<T>): Promise<T> => {
    try {
      return await body;
    } catch (err) {
      noteUnlessGivenUp(err);
      throw err;
    }
  };
  res.json = () => watched(json());
  res.text = () => watched(text());
}

/**
 * Sends a request like the global `fetch`, and reports a GET that got no
 * answer, a server error, or a body that failed after its headers arrived. A
 * request the page gave up is not reported: its caller knows whether that
 * was a failure.
 *
 * @param input - The address.
 * @param init - The request's options.
 * @returns The answer, whatever its status.
 */
export async function liveFetch(input: RequestInfo | URL, init?: RequestInit): Promise<Response> {
  if ((init?.method ?? "GET").toUpperCase() !== "GET") return fetch(input, init);
  try {
    const res = await fetch(input, init);
    if (res.status >= 500) noteReadFailed();
    else if (res.ok) watchBody(res);
    return res;
  } catch (err) {
    noteUnlessGivenUp(err);
    throw err;
  }
}
