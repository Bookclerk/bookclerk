/**
 * A fake GraphicAudio (store and Access App) for the unit tests: a `fetch` that answers every request
 * from one handler, records it, and stands in for the isolate's global
 * `fetch` while a test runs. Loopback requests (the database test kit's
 * binding) go to the real `fetch`.
 */

/** The store origin the tests point the plugin at. */
export const STORE = "https://store.ga.test";

/** The Access App origin the tests point the plugin at. */
export const ACCESS = "https://app.ga.test/access";

/** One request the fake saw. */
export interface Seen {
  /** HTTP method. */
  readonly method: string;
  /** Full URL. */
  readonly url: string;
  /** The URL's path. */
  readonly path: string;
  /** The URL's query. */
  readonly query: URLSearchParams;
  /** Request headers, lower-cased names. */
  readonly headers: Record<string, string>;
  /** The request body, as text. */
  readonly body: string;
}

/** Answers one request: a response, a JSON body, or `undefined` for a 404. */
export type Handler = (seen: Seen) => unknown;

/** The fake. */
export interface FakeStore {
  /** Every request so far. */
  readonly seen: Seen[];
  /** The paths requested so far, in order. */
  readonly paths: () => string[];
  /** Puts the real `fetch` back. */
  readonly restore: () => void;
}

/**
 * A JSON response.
 *
 * @param body - Body to encode.
 * @param status - HTTP status.
 * @param headers - Extra headers.
 * @returns The response.
 */
export function json(body: unknown, status = 200, headers: Record<string, string> = {}): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json", ...headers },
  });
}

/**
 * An HTML response.
 *
 * @param body - The page.
 * @param status - HTTP status.
 * @param headers - Extra headers.
 * @returns The response.
 */
export function html(body: string, status = 200, headers: HeadersInit = {}): Response {
  const h = new Headers(headers);
  h.set("content-type", "text/html");
  return new Response(body, { status, headers: h });
}

/**
 * Installs the fake as the global `fetch`.
 *
 * @param handler - Answers every request.
 * @returns The fake; call `restore()` when the test ends.
 */
export function installFake(handler: Handler): FakeStore {
  const seen: Seen[] = [];
  const real = globalThis.fetch;
  globalThis.fetch = async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
    const request = new Request(input, init);
    // The database test kit serves its binding on loopback.
    if (/^http:\/\/(127\.0\.0\.1|\[::1\]|localhost)[:/]/.test(request.url)) {
      return real(input, init);
    }
    const headers: Record<string, string> = {};
    request.headers.forEach((value, name) => {
      headers[name] = value;
    });
    const url = new URL(request.url);
    const entry: Seen = {
      method: request.method,
      url: request.url,
      path: url.pathname,
      query: url.searchParams,
      headers,
      body: await request.text(),
    };
    seen.push(entry);
    const answer = await handler(entry);
    if (answer === undefined) return new Response("not found", { status: 404 });
    return answer instanceof Response ? answer : json(answer);
  };
  return {
    seen,
    paths: () => seen.map((s) => s.path),
    restore: () => {
      globalThis.fetch = real;
    },
  };
}
