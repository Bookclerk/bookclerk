/**
 * A fake Chirp for the unit tests: a `fetch` that answers GraphQL operations
 * and file downloads from handlers, records every request, and stands in
 * for the isolate's global `fetch` while a test runs. Loopback requests (the
 * database test kit's binding) go to the real `fetch`.
 */

/** The endpoint the fake answers GraphQL on. */
export const GRAPHQL_URL = "https://api.chirp.test/graphql";

/** One request the fake saw. */
export interface Seen {
  /** HTTP method. */
  readonly method: string;
  /** Full URL. */
  readonly url: string;
  /** Request headers, lower-cased names. */
  readonly headers: Record<string, string>;
  /** The GraphQL operation name, for a GraphQL request. */
  readonly operation: string | undefined;
  /** The GraphQL variables, for a GraphQL request. */
  readonly variables: Record<string, unknown>;
}

/** Answers one GraphQL operation: a JSON body, or a whole response. */
export type GraphqlHandler = (seen: Seen) => unknown;

/** Answers one non-GraphQL request, or `undefined` for a 404. */
export type FileHandler = (seen: Seen) => Response | undefined;

/** The fake. */
export interface FakeChirp {
  /** Every request so far. */
  readonly seen: Seen[];
  /** GraphQL requests so far. */
  readonly operations: () => (string | undefined)[];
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
 * Installs the fake as the global `fetch`.
 *
 * @param graphql - Answers GraphQL requests to {@link GRAPHQL_URL}.
 * @param files - Answers every other request.
 * @returns The fake; call `restore()` when the test ends.
 */
export function installFake(
  graphql: GraphqlHandler,
  files: FileHandler = () => undefined,
): FakeChirp {
  const seen: Seen[] = [];
  const real = globalThis.fetch;
  globalThis.fetch = async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
    const request = new Request(input, init);
    // The database test kit serves its binding on loopback.
    if (/^http:\/\/(127\.0\.0\.1|\[::1\]|localhost)[:/]/.test(request.url))
      return real(input, init);
    const headers: Record<string, string> = {};
    request.headers.forEach((value, name) => {
      headers[name] = value;
    });
    const isGraphql = request.url === GRAPHQL_URL && request.method === "POST";
    let operation: string | undefined;
    let variables: Record<string, unknown> = {};
    if (isGraphql) {
      const body = JSON.parse(await request.text()) as {
        operationName?: string;
        variables?: Record<string, unknown>;
      };
      operation = body.operationName;
      variables = body.variables ?? {};
    }
    const entry: Seen = { method: request.method, url: request.url, headers, operation, variables };
    seen.push(entry);
    if (isGraphql) {
      const answer = await graphql(entry);
      return answer instanceof Response ? answer : json(answer);
    }
    return files(entry) ?? new Response("not found", { status: 404 });
  };
  return {
    seen,
    operations: () => seen.filter((s) => s.url === GRAPHQL_URL).map((s) => s.operation),
    restore: () => {
      globalThis.fetch = real;
    },
  };
}
