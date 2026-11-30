/**
 * Reaches the deliverability checkers over HTTPS.
 *
 * {@link HttpCheckers} asks Postmark's spam check, Cloudflare's
 * DNS-over-HTTPS resolver and mail-tester.com with `fetch`, which the host
 * holds to the `domains` the operator approved, so a refused host fails
 * that one check and nothing else. Answers are read up to
 * {@link MAX_ANSWER_BYTES} and handed, unparsed, to `deliverability.ts`.
 * Errors never carry the message, a setting or the checker's own text.
 *
 * @module
 */

import { DOH_URL, MAIL_TESTER_URL, MAX_ANSWER_BYTES, POSTMARK_URL } from "./deliverability.ts";

/** How long one checker request may take, in milliseconds. */
export const REQUEST_TIMEOUT_MS = 20_000;

/**
 * The checkers' answers, as text; tests swap in canned ones. Each method
 * resolves to the answer's body, or rejects with a {@link CheckerFailure}.
 */
export interface Checkers {
  /**
   * Posts a composed message to Postmark's spam check.
   *
   * @param raw - The whole message, CRLF line ends.
   * @returns The answer's body.
   */
  spamcheck(raw: string): Promise<string>;

  /**
   * Looks up a name's TXT records over DNS-over-HTTPS.
   *
   * @param name - The DNS name.
   * @returns The answer's body.
   */
  txt(name: string): Promise<string>;

  /**
   * Reads one mail-tester result as JSON.
   *
   * @param id - The test address's local part (`<account>-<token>`).
   * @returns The answer's body.
   */
  mailTester(id: string): Promise<string>;

  /**
   * Waits between mail-tester polls.
   *
   * @param ms - How long.
   */
  pause(ms: number): Promise<void>;
}

/** Why a checker could not be asked, in words the operator can act on. */
export class CheckerFailure extends Error {
  /**
   * Creates a failure.
   *
   * @param message - A short reason, without the message or settings.
   */
  constructor(message: string) {
    super(message);
    this.name = "CheckerFailure";
  }
}

/**
 * Why a host could not be reached.
 *
 * @param host - The checker's host.
 * @returns The failure.
 */
function unreachable(host: string): CheckerFailure {
  return new CheckerFailure(
    `${host} could not be reached; approve it in the plugin's network settings, or try again later`,
  );
}

/**
 * Sends a request and reads its body up to {@link MAX_ANSWER_BYTES}.
 *
 * @param url - Where.
 * @param init - The request.
 * @param host - The checker's host, for errors.
 * @returns The body, as text.
 * @throws {CheckerFailure} When the host can't be reached, answers with an
 *   error status, sends too much or sends something that is not UTF-8.
 */
export async function readCapped(url: string, init: RequestInit, host: string): Promise<string> {
  let response: Response;
  try {
    response = await fetch(url, { ...init, signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS) });
  } catch {
    throw unreachable(host);
  }
  if (response.status < 200 || response.status > 299) {
    await response.body?.cancel().catch(() => undefined);
    // The host refuses a destination the grant does not cover with a typed
    // 403 of its own.
    if (response.headers.get("x-bookclerk-error") === "network_not_granted") {
      throw new CheckerFailure(
        `${host} is not approved; approve it in the plugin's network settings`,
      );
    }
    throw new CheckerFailure(`${host} answered HTTP ${response.status}`);
  }
  const chunks: Uint8Array[] = [];
  let total = 0;
  if (response.body !== null) {
    const reader = response.body.getReader();
    for (;;) {
      let chunk: ReadableStreamReadResult<Uint8Array>;
      try {
        chunk = await reader.read();
      } catch {
        throw unreachable(host);
      }
      if (chunk.done) break;
      total += chunk.value.length;
      if (total > MAX_ANSWER_BYTES) {
        await reader.cancel().catch(() => undefined);
        throw new CheckerFailure(`${host} sent too long an answer`);
      }
      chunks.push(chunk.value);
    }
  }
  const body = new Uint8Array(total);
  let at = 0;
  for (const chunk of chunks) {
    body.set(chunk, at);
    at += chunk.length;
  }
  try {
    return new TextDecoder("utf-8", { fatal: true }).decode(body);
  } catch {
    throw new CheckerFailure(`${host} sent an answer that is not text`);
  }
}

/** The checkers over HTTPS. */
export class HttpCheckers implements Checkers {
  /**
   * Posts a composed message to Postmark's spam check.
   *
   * @param raw - The whole message.
   * @returns The answer's body.
   */
  spamcheck(raw: string): Promise<string> {
    return readCapped(
      POSTMARK_URL,
      {
        method: "POST",
        headers: { "content-type": "application/json", accept: "application/json" },
        body: JSON.stringify({ email: raw, options: "long" }),
      },
      "spamcheck.postmarkapp.com",
    );
  }

  /**
   * Looks up TXT records over DNS-over-HTTPS.
   *
   * @param name - The DNS name.
   * @returns The answer's body.
   */
  txt(name: string): Promise<string> {
    const url = new URL(DOH_URL);
    url.searchParams.set("name", name);
    url.searchParams.set("type", "TXT");
    return readCapped(
      url.toString(),
      { headers: { accept: "application/dns-json" } },
      "cloudflare-dns.com",
    );
  }

  /**
   * Reads one mail-tester result.
   *
   * @param id - The test address's local part.
   * @returns The answer's body.
   */
  mailTester(id: string): Promise<string> {
    const url = new URL(`${MAIL_TESTER_URL}/${encodeURIComponent(id)}`);
    url.searchParams.set("format", "json");
    return readCapped(
      url.toString(),
      { headers: { accept: "application/json" } },
      "www.mail-tester.com",
    );
  }

  /**
   * Waits.
   *
   * @param ms - How long.
   * @returns When the time is up.
   */
  pause(ms: number): Promise<void> {
    return new Promise((resolve) => setTimeout(resolve, ms));
  }
}
